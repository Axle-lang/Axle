# 04 — ANALYSE SÉMANTIQUE (nexus_sema)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter la résolution de noms, le type checking, l'inférence de types, et la vérification des exceptions checked.
> **Prérequis** : Parser (03) + AST (02) complétés
> **Crate** : `crates/nexus_sema/`
> **Estimation** : 3-4 semaines

---

## SOMMAIRE

1. [Vue d'ensemble des passes](#1-vue-densemble-des-passes)
2. [Pass 1 : Résolution des noms](#2-pass-1--résolution-des-noms)
3. [Pass 2 : Type checking](#3-pass-2--type-checking)
4. [Pass 3 : Inférence de types](#4-pass-3--inférence-de-types)
5. [Pass 4 : Exception checking](#5-pass-4--exception-checking)
6. [Table des symboles](#6-table-des-symboles)
7. [Règles de typage complètes](#7-règles-de-typage-complètes)
8. [Generics (monomorphisation)](#8-generics-monomorphisation)
9. [Messages d'erreur](#9-messages-derreur)
10. [Critères de validation](#10-critères-de-validation)

---

## 1. Vue d'Ensemble des Passes

L'analyse sémantique s'exécute en **4 passes séquentielles** sur l'AST :

```
AST brut (du parser)
    │
    ▼ Pass 1 : Résolution des noms
    │  → Chaque identifiant est lié à sa déclaration
    │  → Erreurs : "undefined variable", "duplicate declaration"
    │
    ▼ Pass 2 : Type checking
    │  → Chaque expression a un type vérifié
    │  → Erreurs : "type mismatch", "cannot assign to immut"
    │
    ▼ Pass 3 : Inférence de types
    │  → Les `var x = ...` sans type explicite sont résolus
    │  → Erreurs : "cannot infer type"
    │
    ▼ Pass 4 : Exception checking
    │  → Chaque appel à une fonction throws est vérifié
    │  → Erreurs : "unhandled exception"
    │
    ▼ AST annoté (types résolus sur chaque nœud)
```

### Interface publique

```rust
pub fn analyze(program: &ast::Program) -> Result<TypedProgram, Vec<SemanticError>> {
    let mut symbol_table = SymbolTable::new();

    // Pass 1 : collecter toutes les déclarations top-level
    collect_declarations(&mut symbol_table, program)?;

    // Pass 2 : résoudre les noms et vérifier les types
    let typed = resolve_and_check(&symbol_table, program)?;

    // Pass 3 : inférence des types manquants
    let inferred = infer_types(&symbol_table, typed)?;

    // Pass 4 : vérifier les exceptions
    check_exceptions(&symbol_table, &inferred)?;

    Ok(inferred)
}
```

---

## 2. Pass 1 : Résolution des Noms

### Objectif

Chaque identifiant utilisé dans le code doit pointer vers une déclaration connue. On construit une table des symboles hiérarchique (scopes imbriqués).

### Scopes

```
Global scope
├── function main
│   ├── var x: i32
│   ├── if block
│   │   └── var y: i32
│   └── for block
│       └── var i: i32
├── function foo
│   └── var z: string
├── struct User
├── class Counter
│   ├── field value: i64
│   ├── method increment
│   │   └── ...
│   └── constructor
└── import ArrayList from "std/collections"
```

### Règles de résolution

1. **Chercher dans le scope courant** → puis scope parent → ... → scope global
2. **Pas de forward reference pour les variables** : `var x = y; var y = 5;` → erreur
3. **Forward reference OK pour les fonctions et types** : on peut appeler `foo()` avant sa déclaration
4. **Shadowing autorisé** : un scope enfant peut redéclarer une variable du scope parent
5. **Pas de redéclaration dans le même scope** : `var x = 1; var x = 2;` → erreur

### Implémentation

```rust
pub struct SymbolTable {
    scopes: Vec<Scope>,          // Stack de scopes
    current_scope: usize,        // Index du scope courant
}

pub struct Scope {
    parent: Option<usize>,
    symbols: HashMap<String, Symbol>,
    kind: ScopeKind,
}

pub enum ScopeKind {
    Global,
    Function(String),
    Block,
    Class(String),
    Loop,                    // Pour valider break/continue
}

pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub symbol_type: NexusType,
    pub span: Span,
    pub mutability: Mutability,
    pub is_shared: bool,
    pub is_initialized: bool,
}

pub enum SymbolKind {
    Variable,
    Parameter,
    Function { params: Vec<NexusType>, return_type: NexusType, throws: Vec<String> },
    Struct { fields: Vec<(String, NexusType)> },
    Class { fields: Vec<(String, NexusType)>, methods: Vec<String>, base: Option<String> },
    Interface { methods: Vec<(String, Vec<NexusType>, NexusType)> },
    Enum { variants: Vec<String> },
    TypeAlias { target: NexusType },
    Import { source: String },
}
```

---

## 3. Pass 2 : Type Checking

### Objectif

Vérifier que chaque expression a un type cohérent. Annoter chaque nœud `Expression` avec son `resolved_type`.

### Règles principales

```rust
fn check_expression(expr: &Expression, expected: Option<&NexusType>) -> Result<NexusType, SemanticError> {
    match &expr.kind {
        // Littéraux → type évident
        ExpressionKind::IntLiteral(_) => Ok(NexusType::I32),  // Par défaut i32
        ExpressionKind::FloatLiteral(_) => Ok(NexusType::F64), // Par défaut f64
        ExpressionKind::StringLiteral(_) => Ok(NexusType::StringType),
        ExpressionKind::BoolLiteral(_) => Ok(NexusType::Bool),
        ExpressionKind::NullLiteral => Ok(NexusType::Nullable(Box::new(NexusType::Inferred))),

        // Identifiant → lookup dans la table des symboles
        ExpressionKind::Identifier(name) => {
            let symbol = self.lookup(name)?;
            Ok(symbol.symbol_type.clone())
        }

        // Binaire → vérifier compatibilité gauche/droite
        ExpressionKind::Binary { left, op, right } => {
            let left_type = self.check_expression(left, None)?;
            let right_type = self.check_expression(right, None)?;
            self.check_binary_op(&left_type, op, &right_type, expr.span)
        }

        // Appel de fonction
        ExpressionKind::FunctionCall { callee, args, .. } => {
            // Vérifier que callee est une fonction
            // Vérifier le nombre d'arguments
            // Vérifier le type de chaque argument
            // Retourner le type de retour
        }

        // spawn expr → Future<T>
        ExpressionKind::Spawn(inner) => {
            let inner_type = self.check_expression(inner, None)?;
            Ok(NexusType::Future(Box::new(inner_type)))
        }

        // malloc<T>(n) → ptr<T> | null
        ExpressionKind::Malloc { target_type, count } => {
            self.check_expression(count, Some(&NexusType::I64))?;
            Ok(NexusType::Nullable(Box::new(NexusType::Pointer(Box::new(target_type.clone())))))
        }

        // &expr → ptr<T>
        ExpressionKind::AddressOf(inner) => {
            let inner_type = self.check_expression(inner, None)?;
            Ok(NexusType::Pointer(Box::new(inner_type)))
        }

        // *expr → T (si expr est ptr<T>)
        ExpressionKind::Dereference(inner) => {
            let inner_type = self.check_expression(inner, None)?;
            match inner_type {
                NexusType::Pointer(inner) => Ok(*inner),
                _ => Err(SemanticError::new("Cannot dereference non-pointer type", expr.span)),
            }
        }

        // ... autres cas
    }
}
```

### Opérateurs binaires — Table de compatibilité

```rust
fn check_binary_op(&self, left: &NexusType, op: &BinaryOp, right: &NexusType, span: Span)
    -> Result<NexusType, SemanticError>
{
    match op {
        // Arithmétique : les deux côtés doivent être numériques
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
            if !is_numeric(left) || !is_numeric(right) {
                return Err(error("Arithmetic operator requires numeric types", span));
            }
            // String + String = concaténation
            if matches!((left, right, op), (NexusType::StringType, NexusType::StringType, BinaryOp::Add)) {
                return Ok(NexusType::StringType);
            }
            // Promotion : si un côté est f64 et l'autre i32, résultat f64
            Ok(promote_numeric(left, right))
        }

        // Comparaison : les deux côtés doivent être du même type (ou compatible)
        BinaryOp::Eq | BinaryOp::NotEq => {
            if !types_compatible(left, right) {
                return Err(error("Cannot compare incompatible types", span));
            }
            Ok(NexusType::Bool)
        }

        BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
            if !is_ordered(left) || !is_ordered(right) {
                return Err(error("Comparison requires ordered types", span));
            }
            Ok(NexusType::Bool)
        }

        // Logique : les deux côtés doivent être bool
        BinaryOp::And | BinaryOp::Or => {
            expect_type(left, &NexusType::Bool, span)?;
            expect_type(right, &NexusType::Bool, span)?;
            Ok(NexusType::Bool)
        }

        // Bit : les deux côtés doivent être des entiers
        BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor |
        BinaryOp::ShiftLeft | BinaryOp::ShiftRight => {
            if !is_integer(left) || !is_integer(right) {
                return Err(error("Bitwise operator requires integer types", span));
            }
            Ok(promote_integer(left, right))
        }
    }
}

fn is_numeric(ty: &NexusType) -> bool {
    matches!(ty, NexusType::I8 | NexusType::I16 | NexusType::I32 | NexusType::I64 |
                 NexusType::U8 | NexusType::U16 | NexusType::U32 | NexusType::U64 |
                 NexusType::F32 | NexusType::F64)
}

fn is_integer(ty: &NexusType) -> bool {
    matches!(ty, NexusType::I8 | NexusType::I16 | NexusType::I32 | NexusType::I64 |
                 NexusType::U8 | NexusType::U16 | NexusType::U32 | NexusType::U64)
}

/// Promotion numérique : le type le plus large gagne.
/// i32 + i64 → i64
/// i32 + f64 → f64
fn promote_numeric(a: &NexusType, b: &NexusType) -> NexusType {
    // Ordre de promotion : i8 < i16 < i32 < i64 < f32 < f64
    let rank_a = type_rank(a);
    let rank_b = type_rank(b);
    if rank_a >= rank_b { a.clone() } else { b.clone() }
}
```

### Vérifications de statements

```rust
fn check_statement(&mut self, stmt: &Statement, return_type: &NexusType) -> Result<(), SemanticError> {
    match &stmt.kind {
        StatementKind::VariableDecl(v) => {
            // Vérifier que le type de l'initializer matche le type déclaré
            if let (Some(declared), Some(init)) = (&v.var_type, &v.initializer) {
                let init_type = self.check_expression(init, Some(declared))?;
                if !types_assignable(declared, &init_type) {
                    return Err(error(
                        &format!("Type mismatch: expected {}, got {}", declared, init_type),
                        stmt.span,
                    ));
                }
            }
            // Enregistrer dans la symbol table
            self.define_variable(v)?;
        }

        StatementKind::Return(expr) => {
            // Vérifier que le type retourné matche le return type de la fonction
            match expr {
                Some(e) => {
                    let expr_type = self.check_expression(e, Some(return_type))?;
                    if !types_assignable(return_type, &expr_type) {
                        return Err(error("Return type mismatch", stmt.span));
                    }
                }
                None => {
                    if *return_type != NexusType::Void {
                        return Err(error("Missing return value", stmt.span));
                    }
                }
            }
        }

        StatementKind::If { condition, then_block, .. } => {
            let cond_type = self.check_expression(condition, Some(&NexusType::Bool))?;
            if cond_type != NexusType::Bool {
                return Err(error("If condition must be bool", condition.span));
            }
            // Null narrowing : si condition est `x != null`, dans then_block x est non-null
            self.with_null_narrowing(condition, || {
                self.check_block(then_block, return_type)
            })?;
        }

        StatementKind::Unset(name) => {
            // Vérifier que la variable existe et n'est pas déjà unset
            let symbol = self.lookup(name)?;
            // Marquer comme unset dans la table
        }

        // ... autres statements
    }
    Ok(())
}
```

---

## 4. Pass 3 : Inférence de Types

### Algorithme

Pour les déclarations `var x = expr;` sans type explicite :

```rust
fn infer_variable_type(v: &VariableDecl) -> Result<NexusType, SemanticError> {
    if let Some(explicit) = &v.var_type {
        return Ok(explicit.clone());
    }

    if let Some(init) = &v.initializer {
        let inferred = self.check_expression(init, None)?;
        if inferred == NexusType::Inferred {
            return Err(error("Cannot infer type", v.span));
        }
        return Ok(inferred);
    }

    Err(error("Variable must have a type or initializer", v.span))
}
```

### Règles d'inférence des littéraux

| Expression | Type inféré |
|------------|------------|
| `42` | `i32` |
| `42L` ou contexte i64 | `i64` |
| `3.14` | `f64` |
| `"hello"` | `string` |
| `true` / `false` | `bool` |
| `'a'` | `char` |
| `null` | Erreur (besoin de contexte) |
| `[1, 2, 3]` | `i32[3]` |
| `User { ... }` | `User` |
| `spawn foo()` | `Future<ReturnTypeOfFoo>` |
| `malloc<i32>(10)` | `ptr<i32> \| null` |

---

## 5. Pass 4 : Exception Checking

### Règle fondamentale

**Si une fonction appelle une autre fonction qui `throws X`, elle DOIT soit :**
1. **Catcher** X dans un try/catch
2. **Déclarer** `throws X` elle-même

### Algorithme

```rust
fn check_exceptions_in_function(func: &FunctionDecl) -> Result<(), Vec<SemanticError>> {
    let declared_throws: HashSet<String> = func.throws.iter().cloned().collect();
    let mut uncaught: Vec<(String, Span)> = Vec::new();

    // Parcourir chaque appel de fonction dans le body
    visit_calls(&func.body, |call, span, enclosing_try_catches| {
        let callee_throws = get_function_throws(call);

        for exception in callee_throws {
            // Est-ce que c'est catché dans un try/catch englobant ?
            let caught = enclosing_try_catches.iter().any(|tc| tc.catches(&exception));

            // Est-ce que la fonction courante le déclare ?
            let propagated = declared_throws.contains(&exception);

            if !caught && !propagated {
                uncaught.push((exception, span));
            }
        }
    });

    if uncaught.is_empty() {
        Ok(())
    } else {
        Err(uncaught.into_iter().map(|(exc, span)| {
            SemanticError::new(
                &format!("Unhandled exception: {}. Must catch or declare 'throws {}'", exc, exc),
                span,
            )
        }).collect())
    }
}
```

---

## 6. Table des Symboles

### API

```rust
impl SymbolTable {
    pub fn new() -> Self;
    pub fn enter_scope(&mut self, kind: ScopeKind);
    pub fn exit_scope(&mut self);
    pub fn define(&mut self, symbol: Symbol) -> Result<(), SemanticError>;
    pub fn lookup(&self, name: &str) -> Option<&Symbol>;
    pub fn lookup_in_current_scope(&self, name: &str) -> Option<&Symbol>;
    pub fn current_function(&self) -> Option<&str>;
    pub fn is_in_loop(&self) -> bool;
}
```

---

## 7. Règles de Typage Complètes

### Assignabilité

```
T assignable à T                      → toujours OK
i8 → i16 → i32 → i64                 → promotion implicite (widening)
u8 → u16 → u32 → u64                 → promotion implicite
i32 → f64                             → promotion implicite
T → T | null                          → OK (wrapping)
T | null → T                          → ERREUR (besoin de null check)
ptr<T> → ptr<T>                       → OK
Child → Parent                        → OK (upcast)
Parent → Child                        → ERREUR (besoin de cast explicite)
T implements I → I                    → OK
```

### Cast explicite (as)

```
i64 as i32                            → OK (truncation, potentielle perte de données)
f64 as i32                            → OK (truncation)
i32 as f64                            → OK (widening)
ptr<T> as ptr<U>                      → OK (unsafe reinterpret)
Parent as Child                       → OK (downcast, runtime check optionnel)
```

---

## 8. Generics (Monomorphisation)

### Principe

Nexus utilise la **monomorphisation** (comme C++ templates, Rust generics) : chaque utilisation concrète d'un type générique génère une version spécialisée.

```nexus
class ArrayList<T> {
    data: ptr<T>;
    // ...
}

var list1 = ArrayList<i32>();    // Génère ArrayList_i32
var list2 = ArrayList<string>(); // Génère ArrayList_string
```

### Implémentation

```rust
fn monomorphize_type(generic_type: &ClassDecl, concrete_args: &[NexusType]) -> ClassDecl {
    // 1. Créer une copie de la classe
    // 2. Remplacer chaque occurrence du paramètre générique par le type concret
    // 3. Donner un nom unique : "ArrayList_i32"
    // 4. Enregistrer dans la symbol table comme un type concret
    let mut specialized = generic_type.clone();
    specialized.name = format!("{}_{}", generic_type.name,
        concrete_args.iter().map(|t| type_to_mangled_name(t)).collect::<Vec<_>>().join("_")
    );
    // Substituer T → concrete dans tous les champs et méthodes
    substitute_type_params(&mut specialized, &generic_type.generic_params, concrete_args);
    specialized
}
```

---

## 9. Messages d'Erreur

### Format

```
error[E0001]: Type mismatch
 --> main.nx:15:12
  |
15 |     var x: i32 = "hello";
  |            ^^^   ^^^^^^^ expected i32, found string
  |
  = help: consider using a number literal: var x: i32 = 42;
```

### Catalogue d'erreurs sémantiques

| Code | Message | Exemple |
|------|---------|---------|
| E0001 | Type mismatch | `var x: i32 = "hello"` |
| E0002 | Undefined variable | `print(y)` quand y non déclaré |
| E0003 | Duplicate declaration | `var x = 1; var x = 2;` dans même scope |
| E0004 | Cannot assign to immutable | `immut x = 5; x = 10;` |
| E0005 | Unhandled exception | Appel de throws sans catch ni propagation |
| E0006 | Wrong number of arguments | `add(1, 2, 3)` quand add prend 2 params |
| E0007 | Cannot infer type | `var x;` sans initializer ni type |
| E0008 | Break outside loop | `break;` en dehors d'un for/while |
| E0009 | Return type mismatch | `function foo() : i32 { return "hello"; }` |
| E0010 | Non-nullable used without check | `var x: User \| null; x.name;` |
| E0011 | Cannot dereference non-pointer | `var x = 5; *x;` |
| E0012 | Shared without lock | `shared var c = 0; c++;` sans synchronized |

---

## 10. Critères de Validation

### Cette phase est terminée quand :

- [ ] Les types sont correctement résolus sur un programme avec variables, fonctions, structures, classes
- [ ] L'inférence de types fonctionne pour `var x = 42;`
- [ ] Les erreurs de type produisent des messages clairs avec position
- [ ] Les exceptions checked sont vérifiées (catch ou throws obligatoire)
- [ ] Les generics basiques fonctionnent (ArrayList<i32>, HashMap<string, i32>)
- [ ] Null safety : accès à T|null sans check → erreur
- [ ] break/continue → vérifiés (seulement dans les boucles)
- [ ] Tests : au moins 50 programmes compile_pass et 50 compile_fail

### Prochaine étape → `05-SAFETY.md`
