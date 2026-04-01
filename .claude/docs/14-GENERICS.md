# 14 — GENERICS & MONOMORPHISATION

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter les generics de Nexus par monomorphisation (code dupliqué pour chaque type concret).
> **Prérequis** : Sema (04), Codegen (06)
> **Crate** : `crates/nexus_sema/` (module `generics.rs`) + `crates/nexus_codegen/`
> **Estimation** : 2-3 semaines

---

## SOMMAIRE

1. [Modèle de generics Nexus](#1-modèle)
2. [Monomorphisation vs Erasure](#2-monomorphisation)
3. [Résolution dans nexus_sema](#3-résolution)
4. [Algorithme de monomorphisation](#4-algorithme)
5. [Codegen des types monomorphisés](#5-codegen)
6. [Contraintes generics](#6-contraintes)
7. [Cas spéciaux](#7-cas-spéciaux)
8. [Tests requis](#8-tests)
9. [Critères de validation](#9-validation)

---

## 1. Modèle de Generics Nexus

### Syntaxe

```nexus
// Fonction generic
function identity<T>(x: T) : T {
    return x;
}

// Struct generic
struct Pair<A, B> {
    first: A,
    second: B,
}

// Classe generic
class ArrayList<T> {
    data: ptr<T>;
    size: i64;
    add(item: T) : void { ... }
    get(index: i64) : T { ... }
}

// Interface generic
interface Comparable<T> {
    compareTo(other: T) : i32;
}

// Classe avec contrainte
class SortedList<T: Comparable<T>> {
    // T doit implémenter Comparable<T>
}

// Usage
var x = identity<i32>(42);
var pair = Pair<string, i32> { first: "hello", second: 42 };
var list = ArrayList<f64>();
```

### Ce que Nexus NE supporte PAS (v1.0)

- Pas de higher-kinded types (`T<U>`)
- Pas de variance (covariance/contravariance)
- Pas de specialisation partielle
- Pas de generics sur les littéraux (`Array<T, N: const>`)

---

## 2. Monomorphisation vs Erasure

### Décision : Monomorphisation (comme Rust, C++)

| | Monomorphisation | Erasure (Java) |
|--|---|---|
| Principe | Génère une copie du code pour chaque type concret | Un seul code, types effacés au runtime |
| Performance | ✅ Zero-cost, code spécialisé | ❌ Overhead boxing/unboxing |
| Taille binaire | ⚠️ Plus gros (duplication) | ✅ Plus petit |
| Complexité compilo | Moyenne | Faible |
| **Choix Nexus** | **✅ Oui** | Non |

### Exemple concret

```nexus
var a = identity<i32>(42);
var b = identity<string>("hello");
```

Le compilateur génère :

```
function identity_i32(x: i32) : i32 { return x; }
function identity_string(x: string) : string { return x; }
```

---

## 3. Résolution dans nexus_sema

### Phase 1 : Collecte des usages

Pendant le type checking, collecter TOUS les usages concrets de types generics :

```rust
// crates/nexus_sema/src/generics.rs

/// Un usage concret d'un type/fonction generic.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Instantiation {
    pub template_name: String,       // "identity", "ArrayList", "Pair"
    pub type_args: Vec<NexusType>,   // [I32], [F64], [StringType, I32]
}

pub struct GenericCollector {
    /// Toutes les instanciations rencontrées
    pub instantiations: HashSet<Instantiation>,
}

impl GenericCollector {
    /// Appelé quand on rencontre `identity<i32>(42)`
    pub fn record_function_call(&mut self, name: &str, type_args: &[NexusType]) {
        self.instantiations.insert(Instantiation {
            template_name: name.to_string(),
            type_args: type_args.to_vec(),
        });
    }

    /// Appelé quand on rencontre `ArrayList<f64>()`
    pub fn record_type_usage(&mut self, name: &str, type_args: &[NexusType]) {
        self.instantiations.insert(Instantiation {
            template_name: name.to_string(),
            type_args: type_args.to_vec(),
        });
    }
}
```

### Phase 2 : Inférence des type args

Souvent les type args ne sont pas explicites :

```nexus
var x = identity(42);  // T inféré comme i32
var list = ArrayList();  // ❌ Erreur : impossible d'inférer T sans contexte
list.add(42);            // Avec ça, T = i32
```

```rust
/// Infère les type args d'un appel generic.
/// identity(42) → T = i32 (déduit du type de l'argument)
pub fn infer_type_args(
    generic_params: &[GenericParam],  // [T]
    param_types: &[NexusType],        // [T] (types des paramètres de la fonction)
    arg_types: &[NexusType],          // [I32] (types des arguments fournis)
) -> Result<Vec<NexusType>, TypeError> {
    let mut substitution: HashMap<String, NexusType> = HashMap::new();

    for (param_type, arg_type) in param_types.iter().zip(arg_types.iter()) {
        unify(param_type, arg_type, &mut substitution)?;
    }

    // Vérifier que tous les generic params ont été inférés
    let mut result = Vec::new();
    for gp in generic_params {
        match substitution.get(&gp.name) {
            Some(ty) => result.push(ty.clone()),
            None => return Err(TypeError::CannotInferGenericParam(gp.name.clone())),
        }
    }

    Ok(result)
}

/// Unification simple : matche un type template avec un type concret.
fn unify(
    template: &NexusType,
    concrete: &NexusType,
    subst: &mut HashMap<String, NexusType>,
) -> Result<(), TypeError> {
    match template {
        NexusType::Named { name, generic_args } if generic_args.is_empty() => {
            // C'est peut-être un type parameter (T)
            if is_type_parameter(name) {
                if let Some(existing) = subst.get(name) {
                    if existing != concrete {
                        return Err(TypeError::ConflictingInference(name.clone()));
                    }
                } else {
                    subst.insert(name.clone(), concrete.clone());
                }
            }
            Ok(())
        }
        NexusType::Pointer(inner) => {
            if let NexusType::Pointer(concrete_inner) = concrete {
                unify(inner, concrete_inner, subst)
            } else {
                Err(TypeError::Mismatch(template.clone(), concrete.clone()))
            }
        }
        NexusType::Array { element_type, .. } => {
            if let NexusType::Array { element_type: concrete_elem, .. } = concrete {
                unify(element_type, concrete_elem, subst)
            } else {
                Err(TypeError::Mismatch(template.clone(), concrete.clone()))
            }
        }
        // Les types concrets doivent matcher exactement
        _ => {
            if template == concrete { Ok(()) }
            else { Err(TypeError::Mismatch(template.clone(), concrete.clone())) }
        }
    }
}
```

---

## 4. Algorithme de Monomorphisation

### Étape 1 : Substitution

Remplacer chaque occurrence du type parameter par le type concret dans l'AST :

```rust
/// Crée une copie de la fonction avec les types substitués.
pub fn monomorphize_function(
    template: &FunctionDecl,
    type_args: &[NexusType],
    generic_params: &[GenericParam],
) -> FunctionDecl {
    let substitution: HashMap<String, NexusType> = generic_params.iter()
        .zip(type_args.iter())
        .map(|(gp, ty)| (gp.name.clone(), ty.clone()))
        .collect();

    let mut mono = template.clone();

    // Renommer : identity → identity_i32
    mono.name = mangled_name(&template.name, type_args);

    // Substituer les types dans les paramètres
    for param in &mut mono.params {
        param.param_type = substitute_type(&param.param_type, &substitution);
    }

    // Substituer le type de retour
    mono.return_type = substitute_type(&mono.return_type, &substitution);

    // Substituer dans le body (toutes les expressions et types)
    substitute_block(&mut mono.body, &substitution);

    // Supprimer les generic params (c'est maintenant concret)
    mono.generic_params.clear();

    mono
}

fn substitute_type(ty: &NexusType, subst: &HashMap<String, NexusType>) -> NexusType {
    match ty {
        NexusType::Named { name, generic_args } if generic_args.is_empty() => {
            if let Some(replacement) = subst.get(name) {
                replacement.clone()
            } else {
                ty.clone()
            }
        }
        NexusType::Named { name, generic_args } => {
            NexusType::Named {
                name: name.clone(),
                generic_args: generic_args.iter()
                    .map(|t| substitute_type(t, subst))
                    .collect(),
            }
        }
        NexusType::Pointer(inner) => {
            NexusType::Pointer(Box::new(substitute_type(inner, subst)))
        }
        NexusType::Array { element_type, size } => {
            NexusType::Array {
                element_type: Box::new(substitute_type(element_type, subst)),
                size: *size,
            }
        }
        NexusType::Nullable(inner) => {
            NexusType::Nullable(Box::new(substitute_type(inner, subst)))
        }
        NexusType::Future(inner) => {
            NexusType::Future(Box::new(substitute_type(inner, subst)))
        }
        _ => ty.clone(),
    }
}
```

### Étape 2 : Name mangling

```rust
/// ArrayList<i32> → "ArrayList_i32"
/// Pair<string, f64> → "Pair_string_f64"
/// identity<i32> → "identity_i32"
fn mangled_name(base: &str, type_args: &[NexusType]) -> String {
    if type_args.is_empty() { return base.to_string(); }
    let args_str = type_args.iter()
        .map(|t| mangle_type(t))
        .collect::<Vec<_>>()
        .join("_");
    format!("{}_{}", base, args_str)
}

fn mangle_type(ty: &NexusType) -> String {
    match ty {
        NexusType::I8 => "i8".into(),
        NexusType::I16 => "i16".into(),
        NexusType::I32 => "i32".into(),
        NexusType::I64 => "i64".into(),
        NexusType::U8 => "u8".into(),
        NexusType::U16 => "u16".into(),
        NexusType::U32 => "u32".into(),
        NexusType::U64 => "u64".into(),
        NexusType::F32 => "f32".into(),
        NexusType::F64 => "f64".into(),
        NexusType::Bool => "bool".into(),
        NexusType::StringType => "string".into(),
        NexusType::Pointer(inner) => format!("ptr_{}", mangle_type(inner)),
        NexusType::Named { name, generic_args } => {
            if generic_args.is_empty() { name.clone() }
            else { mangled_name(name, generic_args) }
        }
        _ => "unknown".into(),
    }
}
```

### Étape 3 : Insertion dans le programme

```rust
/// Après la collecte, monomorphise tout et ajoute au programme.
pub fn monomorphize_program(program: &mut Program, instantiations: &HashSet<Instantiation>) {
    let templates: HashMap<String, &Declaration> = program.declarations.iter()
        .filter(|d| d.has_generic_params())
        .map(|d| (d.name().to_string(), d))
        .collect();

    let mut new_declarations = vec![];

    for inst in instantiations {
        if let Some(template) = templates.get(&inst.template_name) {
            match &template.kind {
                DeclarationKind::Function(f) => {
                    let mono_fn = monomorphize_function(f, &inst.type_args, &f.generic_params);
                    new_declarations.push(Declaration {
                        kind: DeclarationKind::Function(mono_fn),
                        span: template.span,
                        id: NodeId::new(), // Nouveau ID
                        annotations: template.annotations.clone(),
                        is_export: false,
                    });
                }
                DeclarationKind::Struct(s) => {
                    let mono_struct = monomorphize_struct(s, &inst.type_args, &s.generic_params);
                    new_declarations.push(Declaration {
                        kind: DeclarationKind::Struct(mono_struct),
                        // ...
                    });
                }
                DeclarationKind::Class(c) => {
                    let mono_class = monomorphize_class(c, &inst.type_args, &c.generic_params);
                    new_declarations.push(Declaration {
                        kind: DeclarationKind::Class(mono_class),
                        // ...
                    });
                }
                _ => {}
            }
        }
    }

    // Ajouter les declarations monomorphisées
    program.declarations.extend(new_declarations);

    // Supprimer les templates (ou les garder pour la doc)
}
```

---

## 5. Codegen des Types Monomorphisés

Après monomorphisation, le codegen ne voit que des types concrets. Pas de logique generic dans le codegen.

```rust
// Avant monomorphisation : ArrayList<T> avec T non résolu
// Après monomorphisation : ArrayList_i32 avec T remplacé par i32

// Le codegen traite ArrayList_i32 comme une classe normale :
// - Struct LLVM : { ptr, i64, i64 } (data: ptr to i32, size, capacity)
// - Méthodes : ArrayList_i32_add(self, i32), ArrayList_i32_get(self, i64) : i32
```

### Mapping LLVM des structs monomorphisés

```rust
fn get_struct_llvm_type(&mut self, name: &str, fields: &[StructField]) -> StructType {
    // Si déjà créé, retourner le cache
    if let Some(ty) = self.struct_types.get(name) {
        return *ty;
    }

    let field_types: Vec<BasicTypeEnum> = fields.iter()
        .map(|f| self.nexus_type_to_llvm(&f.field_type))
        .collect();

    let struct_type = self.context.opaque_struct_type(name);
    struct_type.set_body(&field_types, false);

    self.struct_types.insert(name.to_string(), struct_type);
    struct_type
}
```

---

## 6. Contraintes Generics

### Syntaxe

```nexus
class SortedList<T: Comparable<T>> { ... }

function max<T: Comparable<T>>(a: T, b: T) : T {
    if (a.compareTo(b) > 0) { return a; }
    return b;
}
```

### Vérification

Pendant le type checking, quand `SortedList<User>` est utilisé, vérifier que `User` implémente `Comparable<User>`.

```rust
fn check_generic_constraints(
    type_arg: &NexusType,
    constraint: &str,        // "Comparable"
    generic_args: &[NexusType],
    symbol_table: &SymbolTable,
) -> Result<(), TypeError> {
    // Résoudre le type concret
    let type_name = match type_arg {
        NexusType::Named { name, .. } => name,
        _ => return Err(TypeError::PrimitiveCannotImplement(type_arg.clone(), constraint.into())),
    };

    // Vérifier que la classe/struct implémente l'interface
    let type_decl = symbol_table.find_type(type_name)
        .ok_or(TypeError::UndefinedType(type_name.clone()))?;

    match type_decl {
        TypeDecl::Class(c) => {
            if !c.interfaces.contains(&constraint.to_string()) {
                return Err(TypeError::MissingConstraint(
                    type_name.clone(), constraint.to_string()
                ));
            }
        }
        _ => {
            return Err(TypeError::CannotConstraint(type_name.clone(), constraint.to_string()));
        }
    }

    Ok(())
}
```

---

## 7. Cas Spéciaux

### Generics récursifs

```nexus
class TreeNode<T> {
    value: T;
    left: TreeNode<T> | null;
    right: TreeNode<T> | null;
}
```

Fonctionne naturellement : `TreeNode<i32>` a des champs `left: TreeNode_i32 | null`.

### Generics imbriqués

```nexus
var map = HashMap<string, ArrayList<i32>>();
```

Instanciations générées :
1. `ArrayList_i32`
2. `HashMap_string_ArrayList_i32`

### Fonctions génériques dans classes génériques

```nexus
class Container<T> {
    transform<U>(f: fn(T) : U) : Container<U> { ... }
}

var c = Container<i32>();
var d = c.transform<string>(x => "${x}");
```

Instanciations :
1. `Container_i32`
2. `Container_string`
3. `Container_i32_transform_string`

---

## 8. Tests Requis

```nexus
// Fonction generic basique
function identity<T>(x: T) : T { return x; }
assert(identity<i32>(42) == 42);
assert(identity<string>("hello") == "hello");

// Inférence
assert(identity(42) == 42);
assert(identity("hello") == "hello");

// Struct generic
struct Pair<A, B> { first: A, second: B, }
var p = Pair<string, i32> { first: "age", second: 25 };
assert(p.first == "age");
assert(p.second == 25);

// Classe generic
class Box<T> {
    value: T;
    constructor(v: T) { this.value = v; }
    get() : T { return this.value; }
}
var b = Box<f64>(3.14);
assert(b.get() == 3.14);

// ArrayList<T> from stdlib
var list = ArrayList<i32>();
list.add(1);
list.add(2);
list.add(3);
assert(list.get(0) == 1);
assert(list.size() == 3);

// Contrainte
interface Printable { toString() : string; }
function printItem<T: Printable>(item: T) : void { print(item.toString()); }
```

### Compile-fail

```nexus
// ❌ Contrainte non satisfaite
interface Sortable { sort() : void; }
function needsSortable<T: Sortable>(x: T) : void {}
needsSortable<i32>(42);  // i32 n'implémente pas Sortable
// EXPECTED_ERROR: Missing constraint
```

```nexus
// ❌ Type arg manquant, non inférable
function twoTypes<A, B>(x: A) : B { ... }
twoTypes(42);  // B non inférable
// EXPECTED_ERROR: Cannot infer generic parameter
```

---

## 9. Critères de Validation

- [ ] Fonctions generics : instanciation avec types primitifs, string, structs
- [ ] Structs generics : `Pair<A, B>` avec accès aux champs
- [ ] Classes generics : `ArrayList<T>` fonctionne bout en bout
- [ ] Inférence : `identity(42)` infère `T = i32`
- [ ] Contraintes : `T: Comparable` vérifié à la compilation
- [ ] Mangling : pas de collision de noms entre `identity_i32` et `identity_string`
- [ ] Generics imbriqués : `HashMap<string, ArrayList<i32>>`
- [ ] Pas de code generic résiduel après monomorphisation (tout concret)
- [ ] Performance : la monomorphisation ne ralentit pas la compilation de plus de 20%
- [ ] Tests : 15+ programmes avec generics compilent et s'exécutent
