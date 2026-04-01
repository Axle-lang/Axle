# 16 — ANNOTATIONS RUNTIME, RÉFLEXION & RÉFÉRENCES DE FONCTIONS

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter un système d'annotations lisibles au runtime (style Java), la réflexion sur les classes/structs (introspection des champs, méthodes, annotations), et les références de fonctions first-class.
> **Prérequis** : Codegen (06), AST (02), Sema (04)
> **Crates** : `crates/nexus_codegen/` (modules `metadata.rs`, `reflection.rs`), `crates/nexus_runtime/` (module `reflect.rs`)
> **Estimation** : 3-4 semaines

---

## SOMMAIRE

1. [Vue d'ensemble du problème](#1-vue-densemble)
2. [Annotations : modèle complet](#2-annotations)
3. [Table de métadonnées dans le binaire](#3-table-de-métadonnées)
4. [Réflexion : scanner classes, méthodes, fields](#4-réflexion)
5. [API de réflexion Nexus](#5-api-réflexion)
6. [Références de fonctions (first-class)](#6-références-de-fonctions)
7. [Cas d'usage concrets](#7-cas-dusage)
8. [Codegen LLVM](#8-codegen)
9. [Limites et décisions de design](#9-limites)
10. [Tests requis](#10-tests)
11. [Critères de validation](#11-critères)

---

## 1. Vue d'Ensemble

### Le problème fondamental

Un binaire natif (x86/ARM) ne contient **aucune métadonnée** sur les types, classes, ou annotations. Contrairement à :

| Langage | Runtime | Réflexion native |
|---------|---------|-----------------|
| Java | JVM (.class bytecode) | ✅ Oui, complète |
| C# | CLR (.dll IL) | ✅ Oui, complète |
| Python | Interpréteur | ✅ Oui, dynamique |
| Go | Binaire natif | ⚠️ Partielle (interfaces, reflect) |
| Rust | Binaire natif | ❌ Non (pas de reflect) |
| C++ | Binaire natif | ❌ Non (RTTI très limité) |
| **Nexus** | **Binaire natif (LLVM)** | **✅ Oui — on le construit** |

### La solution Nexus

Générer une **table de métadonnées** dans la section `.rodata` du binaire. Cette table contient les informations sur les types, champs, méthodes et annotations, indexées et accessibles via des fonctions runtime.

```
┌─────────────────────────────────────────┐
│           Binaire Nexus compilé          │
├─────────────────────────────────────────┤
│  .text    → Code machine (fonctions)    │
│  .rodata  → Constantes, strings         │
│  .nxmeta  → Table de métadonnées Nexus  │ ← NOUVEAU
│            ├── Types registry           │
│            ├── Fields descriptors       │
│            ├── Methods descriptors      │
│            ├── Annotations data         │
│            └── Constructor registry     │
└─────────────────────────────────────────┘
```

---

## 2. Annotations : Modèle Complet

### Déclaration d'annotations

```nexus
// Définir une annotation custom (comme @interface en Java)
annotation Entity {
    table: string;
}

annotation Column {
    name: string;
    nullable: bool = false;    // Valeur par défaut
    primaryKey: bool = false;
}

annotation Route {
    method: string;
    path: string;
}

annotation Inject {}
annotation Singleton {}
annotation Deprecated { reason: string = ""; }
```

### Utilisation

```nexus
@Entity(table = "users")
class User {
    @Column(name = "id", primaryKey = true)
    id: i64;

    @Column(name = "username")
    name: string;

    @Column(name = "email", nullable = true)
    email: string | null;
}

@Singleton
class UserService {
    @Inject
    db: Database;

    @Route(method = "GET", path = "/users/:id")
    getUser(id: i64) : User throws DatabaseException {
        // ...
    }

    @Deprecated(reason = "Use getUser instead")
    fetchUser(id: i64) : User throws DatabaseException {
        return this.getUser(id);
    }
}
```

### Rétention (quand l'annotation est disponible)

En Java, il y a `@Retention(SOURCE | CLASS | RUNTIME)`. En Nexus :

```nexus
// Par défaut : RUNTIME (toujours disponible au runtime)
// Ça simplifie beaucoup — pas de @Retention à gérer

// Exception : annotations purement compile-time
@CompileOnly  // Annotation qui indique que l'annotation décorée ne sera pas stockée en runtime
annotation Inline {}

@CompileOnly
annotation NoReturn {}
```

**Décision de design** : toutes les annotations sont runtime par défaut. C'est plus simple et plus utile. Le coût mémoire est négligeable (quelques KB dans .rodata).

### Cibles d'annotation

```nexus
// Les annotations peuvent être placées sur :
// - Classes
// - Structs
// - Champs (fields)
// - Méthodes / fonctions
// - Paramètres de fonctions (v2.0)
// - Types (v2.0)
```

### AST — Mise à jour

```rust
// Dans nexus_ast/src/nodes.rs

/// Déclaration d'une annotation custom
#[derive(Debug, Clone)]
pub struct AnnotationDecl {
    pub name: String,
    pub fields: Vec<AnnotationFieldDecl>,
    pub is_compile_only: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct AnnotationFieldDecl {
    pub name: String,
    pub field_type: NexusType,
    pub default_value: Option<Expression>,  // Valeur par défaut
    pub span: Span,
}

// Ajouter dans DeclarationKind :
// DeclarationKind::Annotation(AnnotationDecl)
```

### Lexer — Nouveau keyword

```rust
#[token("annotation")] Annotation,
```

### Parser — Parse annotation declaration

```rust
fn parse_annotation_decl(&mut self) -> Result<AnnotationDecl, ParseError> {
    self.expect(Token::Annotation)?;
    let name = self.expect_identifier()?;
    self.expect(Token::LBrace)?;
    let mut fields = vec![];
    while !self.check(&Token::RBrace) {
        let field_name = self.expect_identifier()?;
        self.expect(Token::Colon)?;
        let field_type = self.parse_type()?;
        let default_value = if self.match_token(&Token::Assign) {
            Some(self.parse_expression()?)
        } else { None };
        self.expect(Token::Semicolon)?;
        fields.push(AnnotationFieldDecl {
            name: field_name, field_type, default_value, span: self.current_span(),
        });
    }
    self.expect(Token::RBrace)?;
    Ok(AnnotationDecl {
        name, fields, is_compile_only: false, span: self.current_span(),
    })
}
```

---

## 3. Table de Métadonnées dans le Binaire

### Structure de la table

```rust
// Structures C-compatible stockées dans le binaire

/// Type descriptor — une entrée par type (class, struct, enum)
#[repr(C)]
pub struct TypeDescriptor {
    pub type_id: u32,               // ID unique du type
    pub name: *const u8,            // Nom du type (null-terminated)
    pub name_len: u32,
    pub kind: u8,                   // 0=struct, 1=class, 2=enum, 3=interface
    pub parent_type_id: u32,        // 0 si pas d'héritage
    pub fields_count: u32,
    pub fields: *const FieldDescriptor,
    pub methods_count: u32,
    pub methods: *const MethodDescriptor,
    pub annotations_count: u32,
    pub annotations: *const AnnotationInstance,
    pub constructor: *const u8,     // Pointeur vers le constructeur (fn ptr), null si aucun
    pub destructor: *const u8,      // Pointeur vers le destructeur, null si aucun
    pub size: u64,                  // sizeof du type en bytes
    pub align: u64,                 // alignment
    pub interfaces_count: u32,
    pub interfaces: *const u32,     // Array de type_ids des interfaces implémentées
}

/// Field descriptor
#[repr(C)]
pub struct FieldDescriptor {
    pub name: *const u8,
    pub name_len: u32,
    pub type_name: *const u8,       // Type sous forme de string ("i32", "string", "User")
    pub type_name_len: u32,
    pub offset: u64,                // Offset en bytes dans la struct/class
    pub size: u64,                  // Taille du champ
    pub annotations_count: u32,
    pub annotations: *const AnnotationInstance,
    pub flags: u32,                 // bit 0: is_shared, bit 1: is_nullable, etc.
}

/// Method descriptor
#[repr(C)]
pub struct MethodDescriptor {
    pub name: *const u8,
    pub name_len: u32,
    pub function_ptr: *const u8,    // Pointeur vers la fonction compilée
    pub return_type: *const u8,     // Type de retour en string
    pub return_type_len: u32,
    pub params_count: u32,
    pub param_names: *const *const u8,
    pub param_types: *const *const u8,
    pub annotations_count: u32,
    pub annotations: *const AnnotationInstance,
    pub flags: u32,                 // bit 0: is_synchronized, bit 1: is_static, etc.
}

/// Instance d'annotation (ex: @Column(name="id", primaryKey=true))
#[repr(C)]
pub struct AnnotationInstance {
    pub annotation_name: *const u8,
    pub annotation_name_len: u32,
    pub fields_count: u32,
    pub fields: *const AnnotationFieldValue,
}

/// Valeur d'un champ d'annotation
#[repr(C)]
pub struct AnnotationFieldValue {
    pub name: *const u8,
    pub name_len: u32,
    pub value_kind: u8,             // 0=string, 1=i64, 2=f64, 3=bool
    pub value_string: *const u8,    // Si kind=0
    pub value_string_len: u32,
    pub value_int: i64,             // Si kind=1
    pub value_float: f64,           // Si kind=2
    pub value_bool: u8,             // Si kind=3
}
```

### Registre global des types

```rust
/// Table globale dans le binaire — accessible via un symbole global
#[repr(C)]
pub struct NexusTypeRegistry {
    pub types_count: u32,
    pub types: *const TypeDescriptor,
}

// Le compilateur génère cette variable globale :
// @__nexus_type_registry = global %NexusTypeRegistry { ... }
```

---

## 4. Réflexion : Scanner Classes, Méthodes, Fields

### Comment ça marche au runtime

```
1. Le compilateur génère les TypeDescriptor pour chaque class/struct
2. Les descriptors sont stockés en .rodata (lecture seule, pas d'alloc)
3. Le registre global pointe vers tous les descriptors
4. L'API de réflexion cherche dans le registre par nom ou ID
5. Les function pointers permettent d'appeler les méthodes dynamiquement
```

### Codegen — Génération des métadonnées

```rust
// crates/nexus_codegen/src/metadata.rs

impl<'ctx> CodeGenerator<'ctx> {
    /// Génère les métadonnées pour tous les types du programme.
    pub fn generate_type_metadata(&mut self, program: &TypedProgram) {
        let mut type_descriptors = vec![];

        for decl in &program.declarations {
            match &decl.kind {
                DeclarationKind::Class(class) => {
                    let desc = self.generate_class_descriptor(class, &decl.annotations);
                    type_descriptors.push(desc);
                }
                DeclarationKind::Struct(strct) => {
                    let desc = self.generate_struct_descriptor(strct, &decl.annotations);
                    type_descriptors.push(desc);
                }
                _ => {}
            }
        }

        // Générer le registre global
        self.generate_type_registry(&type_descriptors);
    }

    fn generate_class_descriptor(
        &mut self,
        class: &ClassDecl,
        annotations: &[Annotation],
    ) -> GlobalValue<'ctx> {
        // 1. Générer les strings des noms (dans .rodata)
        let name_global = self.emit_string_constant(&class.name);

        // 2. Générer les field descriptors
        let field_descs: Vec<GlobalValue> = class.members.iter()
            .filter_map(|m| match m {
                ClassMember::Field(f) => Some(self.generate_field_descriptor(f)),
                _ => None,
            })
            .collect();
        let fields_array = self.emit_array_constant(&field_descs);

        // 3. Générer les method descriptors
        let method_descs: Vec<GlobalValue> = class.members.iter()
            .filter_map(|m| match m {
                ClassMember::Method(m) => Some(self.generate_method_descriptor(m, &class.name)),
                _ => None,
            })
            .collect();
        let methods_array = self.emit_array_constant(&method_descs);

        // 4. Générer les annotation instances
        let annot_instances = self.generate_annotation_instances(annotations);

        // 5. Assembler le TypeDescriptor
        let type_desc = self.type_descriptor_type();
        let constructor_ptr = self.get_function_ptr(&format!("{}_constructor", class.name));
        let destructor_ptr = self.get_function_ptr(&format!("{}_destructor", class.name));

        let desc_value = type_desc.const_named_struct(&[
            self.i32_type.const_int(self.next_type_id() as u64, false).into(),
            name_global.as_pointer_value().into(),
            self.i32_type.const_int(class.name.len() as u64, false).into(),
            self.i8_type.const_int(1, false).into(), // kind = class
            // ... tous les champs
        ]);

        let global = self.module.add_global(type_desc, None, &format!("__nxtype_{}", class.name));
        global.set_initializer(&desc_value);
        global.set_constant(true);
        global
    }

    fn generate_field_descriptor(&mut self, field: &StructField) -> GlobalValue<'ctx> {
        let name_global = self.emit_string_constant(&field.name);
        let type_name = self.emit_string_constant(&format!("{}", field.field_type));
        let offset = self.get_field_offset(&field.name); // Calculé par LLVM DataLayout
        let size = self.get_type_size(&field.field_type);
        let annot_instances = self.generate_annotation_instances(&field.annotations);

        // ... assembler FieldDescriptor
        todo!()
    }

    fn generate_method_descriptor(
        &mut self,
        method: &FunctionDecl,
        class_name: &str,
    ) -> GlobalValue<'ctx> {
        let name_global = self.emit_string_constant(&method.name);
        let mangled = format!("{}_{}", class_name, method.name);
        let fn_ptr = self.module.get_function(&mangled)
            .map(|f| f.as_global_value().as_pointer_value());
        let return_type_str = self.emit_string_constant(&format!("{}", method.return_type));

        // Param names et types
        let param_names: Vec<GlobalValue> = method.params.iter()
            .map(|p| self.emit_string_constant(&p.name))
            .collect();
        let param_types: Vec<GlobalValue> = method.params.iter()
            .map(|p| self.emit_string_constant(&format!("{}", p.param_type)))
            .collect();

        let annot_instances = self.generate_annotation_instances(&method.annotations);

        // ... assembler MethodDescriptor
        todo!()
    }

    fn generate_annotation_instances(
        &mut self,
        annotations: &[Annotation],
    ) -> GlobalValue<'ctx> {
        // Pour chaque annotation :
        //   1. Stocker le nom de l'annotation
        //   2. Stocker chaque champ (nom + valeur)
        //   3. Les valeurs sont sérialisées selon leur type (string/int/float/bool)

        let instances: Vec<_> = annotations.iter()
            .filter(|a| !self.is_compile_only_annotation(&a.name))
            .map(|a| {
                let name = self.emit_string_constant(&a.name);
                let fields: Vec<_> = a.args.iter().map(|arg| {
                    match arg {
                        AnnotationArg::Named { name, value } => {
                            self.generate_annotation_field_value(name, value)
                        }
                        AnnotationArg::Positional(value) => {
                            self.generate_annotation_field_value("value", value)
                        }
                    }
                }).collect();
                // Assembler AnnotationInstance
                todo!()
            })
            .collect();

        self.emit_array_constant(&instances)
    }
}
```

---

## 5. API de Réflexion Nexus

### Module std/reflect

```nexus
import { TypeInfo, FieldInfo, MethodInfo, AnnotationInfo } from "std/reflect";

/// Obtenir les infos d'un type par nom
export function getType(name: string) : TypeInfo | null;

/// Obtenir les infos d'un type depuis une instance
export function typeOf(instance: any) : TypeInfo;

/// Scanner tous les types qui ont une annotation donnée
export function getTypesWithAnnotation(annotationName: string) : ArrayList<TypeInfo>;

/// TypeInfo — Informations sur un type
export class TypeInfo {
    name: string;
    kind: string;                    // "class", "struct", "enum", "interface"
    size: i64;                       // Taille en bytes

    // Héritage
    parent() : TypeInfo | null;
    interfaces() : ArrayList<TypeInfo>;

    // Champs
    fields() : ArrayList<FieldInfo>;
    getField(name: string) : FieldInfo | null;

    // Méthodes
    methods() : ArrayList<MethodInfo>;
    getMethod(name: string) : MethodInfo | null;

    // Annotations
    annotations() : ArrayList<AnnotationInfo>;
    getAnnotation(name: string) : AnnotationInfo | null;
    hasAnnotation(name: string) : bool;

    // Instanciation dynamique
    newInstance() : any;             // Appelle le constructeur par défaut
    newInstance(args: ArrayList<any>) : any;  // Constructeur avec arguments
}

/// FieldInfo — Informations sur un champ
export class FieldInfo {
    name: string;
    typeName: string;               // "i32", "string", "User"
    offset: i64;

    // Annotations
    annotations() : ArrayList<AnnotationInfo>;
    getAnnotation(name: string) : AnnotationInfo | null;
    hasAnnotation(name: string) : bool;

    // Accès dynamique
    getValue(instance: any) : any;
    setValue(instance: any, value: any) : void;
}

/// MethodInfo — Informations sur une méthode
export class MethodInfo {
    name: string;
    returnType: string;
    paramCount: i32;
    paramNames: ArrayList<string>;
    paramTypes: ArrayList<string>;

    // Annotations
    annotations() : ArrayList<AnnotationInfo>;
    getAnnotation(name: string) : AnnotationInfo | null;
    hasAnnotation(name: string) : bool;

    // Invocation dynamique
    invoke(instance: any, args: ArrayList<any>) : any;
}

/// AnnotationInfo — Instance d'annotation lue au runtime
export class AnnotationInfo {
    name: string;

    getString(field: string) : string;
    getInt(field: string) : i64;
    getFloat(field: string) : f64;
    getBool(field: string) : bool;
    has(field: string) : bool;
}
```

### Exemple d'utilisation — ORM simple

```nexus
import { TypeInfo, FieldInfo } from "std/reflect";
import { Database, Connection } from "std/database";

/// Génère un INSERT SQL pour n'importe quel objet @Entity
function insertEntity(conn: Connection, entity: any) : void throws DatabaseException {
    var typeInfo = typeOf(entity);

    // Lire l'annotation @Entity
    var entityAnnot = typeInfo.getAnnotation("Entity");
    if (entityAnnot == null) {
        throw DatabaseException { message: "Type is not an @Entity" };
    }
    var tableName = entityAnnot.getString("table");

    // Construire le SQL
    var columns = ArrayList<string>();
    var values = ArrayList<any>();

    for (var field of typeInfo.fields()) {
        var colAnnot = field.getAnnotation("Column");
        if (colAnnot != null) {
            columns.add(colAnnot.getString("name"));
            values.add(field.getValue(entity));
        }
    }

    var sql = "INSERT INTO ${tableName} (${columns.join(", ")}) VALUES (${placeholders(columns.size())})";
    conn.execute(sql, values);
}

/// Scanne automatiquement les routes
function registerRoutes(server: HttpServer, controller: any) : void {
    var typeInfo = typeOf(controller);

    for (var method of typeInfo.methods()) {
        var routeAnnot = method.getAnnotation("Route");
        if (routeAnnot != null) {
            var httpMethod = routeAnnot.getString("method");
            var path = routeAnnot.getString("path");

            if (httpMethod == "GET") {
                server.get(path, (req, res) => {
                    var result = method.invoke(controller, ArrayList<any>());
                    res.json(200, result);
                });
            } else if (httpMethod == "POST") {
                server.post(path, (req, res) => {
                    var result = method.invoke(controller, ArrayList<any>());
                    res.json(201, result);
                });
            }
        }
    }
}
```

### Exemple d'utilisation — Dependency Injection

```nexus
import { TypeInfo, getTypesWithAnnotation } from "std/reflect";

class Container {
    instances: HashMap<string, any>;

    constructor() {
        this.instances = HashMap<string, any>();
    }

    /// Enregistre et instancie tous les @Singleton
    scanAndRegister() : void {
        var singletons = getTypesWithAnnotation("Singleton");
        for (var typeInfo of singletons) {
            var instance = typeInfo.newInstance();
            this.instances.put(typeInfo.name, instance);
        }

        // Injecter les dépendances @Inject
        for (var typeInfo of singletons) {
            var instance = this.instances.get(typeInfo.name);
            for (var field of typeInfo.fields()) {
                if (field.hasAnnotation("Inject")) {
                    var dependency = this.instances.get(field.typeName);
                    if (dependency != null) {
                        field.setValue(instance, dependency);
                    }
                }
            }
        }
    }

    get<T>(name: string) : T {
        return this.instances.get(name) as T;
    }
}
```

---

## 6. Références de Fonctions (First-Class)

### Syntaxe

```nexus
// Déclarer un type de fonction
type Mapper = fn(i32) : i32;

// Passer une fonction comme argument
function apply(f: fn(i32) : i32, x: i32) : i32 {
    return f(x);
}

// Référencer une fonction existante
function double(x: i32) : i32 { return x * 2; }

var result = apply(double, 21);  // 42

// Stocker dans une variable
var myFunc: fn(i32) : i32 = double;
var r2 = myFunc(10);  // 20

// Lambda
var triple: fn(i32) : i32 = (x) => x * 3;

// Méthode reference (style Java ::)
class Calculator {
    add(a: i32, b: i32) : i32 { return a + b; }
}
var calc = Calculator();
var addRef: fn(i32, i32) : i32 = calc.add;  // Bind this
var sum = addRef(1, 2);  // 3

// Stocker dans un array
var functions: ArrayList<fn(i32) : i32> = ArrayList();
functions.add(double);
functions.add(triple);
functions.add((x) => x + 1);

for (var f of functions) {
    print("${f(10)}");  // 20, 30, 11
}

// Callback / exécution ultérieure
function later(callback: fn() : void) : void {
    // Stocker et exécuter plus tard
    defer callback();
}
```

### Représentation LLVM

Un pointeur de fonction Nexus est un **fat pointer** (2 mots) :

```llvm
; Fonction standalone (pas de capture)
%FnRef = type { ptr, ptr }
; Champ 0 : pointeur vers la fonction
; Champ 1 : pointeur vers le contexte (null pour standalone, this pour méthode, environment pour closure)
```

### Pourquoi un fat pointer ?

| Cas | fn_ptr | context |
|-----|--------|---------|
| Fonction libre `double` | `@double` | `null` |
| Méthode bindée `calc.add` | `@Calculator_add` | pointeur vers `calc` |
| Lambda sans capture `(x) => x * 2` | `@lambda_0` | `null` |
| Lambda avec capture `(x) => x + y` | `@lambda_1` | pointeur vers `{y: captured_val}` |

### Codegen

```rust
fn codegen_function_reference(&mut self, func_name: &str) -> Result<BasicValueEnum, CodegenError> {
    let fn_val = self.module.get_function(func_name)
        .ok_or(CodegenError::UndefinedFunction(func_name.into()))?;
    let fn_ptr = fn_val.as_global_value().as_pointer_value();

    // Créer le fat pointer {fn_ptr, null}
    let fn_ref_type = self.fn_ref_llvm_type();
    let alloca = self.builder.build_alloca(fn_ref_type, "fn_ref")?;
    let fn_ref = fn_ref_type.const_named_struct(&[
        fn_ptr.into(),
        self.ptr_type.const_null().into(), // Pas de contexte
    ]);
    self.builder.build_store(alloca, fn_ref)?;
    Ok(alloca.into())
}

fn codegen_method_reference(
    &mut self,
    object: BasicValueEnum,
    method_name: &str,
    class_name: &str,
) -> Result<BasicValueEnum, CodegenError> {
    let mangled = format!("{}_{}", class_name, method_name);
    let fn_val = self.module.get_function(&mangled)
        .ok_or(CodegenError::UndefinedMethod(class_name.into(), method_name.into()))?;
    let fn_ptr = fn_val.as_global_value().as_pointer_value();

    // Créer le fat pointer {fn_ptr, object_ptr}
    let fn_ref_type = self.fn_ref_llvm_type();
    let fn_ref = fn_ref_type.const_named_struct(&[
        fn_ptr.into(),
        object.into(), // this = l'objet
    ]);

    let alloca = self.builder.build_alloca(fn_ref_type, "method_ref")?;
    self.builder.build_store(alloca, fn_ref)?;
    Ok(alloca.into())
}

/// Appeler via un fn_ref (indirect call)
fn codegen_indirect_call(
    &mut self,
    fn_ref: BasicValueEnum,
    args: &[BasicValueEnum],
    return_type: &NexusType,
) -> Result<BasicValueEnum, CodegenError> {
    // Extraire fn_ptr et context
    let fn_ref_val = self.builder.build_load(
        self.fn_ref_llvm_type(), fn_ref.into_pointer_value(), "fn_ref_loaded"
    )?.into_struct_value();
    let fn_ptr = self.builder.build_extract_value(fn_ref_val, 0, "fn_ptr")?;
    let context = self.builder.build_extract_value(fn_ref_val, 1, "context")?;

    // Si context != null, le passer comme premier argument (this)
    let is_null = self.builder.build_is_null(context.into_pointer_value(), "ctx_null")?;

    let then_bb = self.context.append_basic_block(self.current_function(), "call.with_ctx");
    let else_bb = self.context.append_basic_block(self.current_function(), "call.no_ctx");
    let merge_bb = self.context.append_basic_block(self.current_function(), "call.merge");

    self.builder.build_conditional_branch(is_null, else_bb, then_bb)?;

    // Avec contexte : call fn_ptr(context, args...)
    self.builder.position_at_end(then_bb);
    let mut full_args = vec![context];
    full_args.extend_from_slice(args);
    let result_with_ctx = self.builder.build_indirect_call(
        self.get_fn_type(return_type, full_args.len()),
        fn_ptr.into_pointer_value(),
        &full_args, "call_ctx"
    )?;
    self.builder.build_unconditional_branch(merge_bb)?;

    // Sans contexte : call fn_ptr(args...)
    self.builder.position_at_end(else_bb);
    let result_no_ctx = self.builder.build_indirect_call(
        self.get_fn_type(return_type, args.len()),
        fn_ptr.into_pointer_value(),
        args, "call_noctx"
    )?;
    self.builder.build_unconditional_branch(merge_bb)?;

    // Merge avec phi
    self.builder.position_at_end(merge_bb);
    let phi = self.builder.build_phi(self.nexus_type_to_llvm(return_type), "call_result")?;
    phi.add_incoming(&[
        (&result_with_ctx.try_as_basic_value().left().unwrap(), then_bb),
        (&result_no_ctx.try_as_basic_value().left().unwrap(), else_bb),
    ]);
    Ok(phi.as_basic_value())
}
```

### Closures (lambdas avec capture)

```nexus
var multiplier = 3;
var scale: fn(i32) : i32 = (x) => x * multiplier;  // Capture multiplier
```

Le compilateur détecte les variables capturées et crée un environment :

```rust
// 1. Détecter les captures
fn find_captures(lambda: &Lambda, scope: &Scope) -> Vec<CapturedVar> {
    // Toute variable référencée dans le body qui n'est pas un paramètre
    // et qui est définie dans un scope extérieur
    todo!()
}

// 2. Créer le struct d'environnement
// struct __lambda_0_env { i32 multiplier }

// 3. Allouer et remplir l'environnement
// var env = malloc<__lambda_0_env>(1);
// env.multiplier = multiplier;

// 4. La lambda compilée prend l'env comme premier paramètre
// function __lambda_0(env: ptr<__lambda_0_env>, x: i32) : i32 {
//     return x * env.multiplier;
// }

// 5. Le fn_ref = { __lambda_0, env }
```

---

## 7. Cas d'Usage Concrets

### Pattern : Event listener

```nexus
class EventEmitter {
    listeners: HashMap<string, ArrayList<fn(any) : void>>;

    on(event: string, callback: fn(any) : void) : void {
        if (!this.listeners.containsKey(event)) {
            this.listeners.put(event, ArrayList<fn(any) : void>());
        }
        this.listeners.get(event).add(callback);
    }

    emit(event: string, data: any) : void {
        if (this.listeners.containsKey(event)) {
            for (var listener of this.listeners.get(event)) {
                listener(data);
            }
        }
    }
}

// Usage
var emitter = EventEmitter();
emitter.on("message", (data) => {
    print("Received: ${data}");
});
emitter.emit("message", "Hello!");
```

### Pattern : Plugin system

```nexus
import { getTypesWithAnnotation, TypeInfo } from "std/reflect";

annotation Plugin { name: string; version: string; }

interface PluginInterface {
    init() : void;
    execute(input: string) : string;
}

function loadPlugins() : ArrayList<PluginInterface> {
    var plugins = ArrayList<PluginInterface>();
    var pluginTypes = getTypesWithAnnotation("Plugin");

    for (var typeInfo of pluginTypes) {
        var instance = typeInfo.newInstance();
        if (instance is PluginInterface) {
            var plugin = instance as PluginInterface;
            var meta = typeInfo.getAnnotation("Plugin");
            print("Loading plugin: ${meta.getString("name")} v${meta.getString("version")}");
            plugin.init();
            plugins.add(plugin);
        }
    }
    return plugins;
}
```

### Pattern : Serialization/Deserialization automatique

```nexus
import { TypeInfo, FieldInfo } from "std/reflect";
import { JSON, JsonValue } from "std/json";

function serialize(obj: any) : string {
    var typeInfo = typeOf(obj);
    var json = HashMap<string, JsonValue>();

    for (var field of typeInfo.fields()) {
        var value = field.getValue(obj);
        // Convertir en JsonValue selon le type
        json.put(field.name, toJsonValue(value, field.typeName));
    }
    return JSON.stringify(JsonValue.Object(json));
}

function deserialize<T>(json: string, typeName: string) : T {
    var typeInfo = getType(typeName);
    var data = JSON.parse(json);
    var instance = typeInfo.newInstance();

    for (var field of typeInfo.fields()) {
        var jsonVal = data.get(field.name);
        if (jsonVal != null) {
            field.setValue(instance, fromJsonValue(jsonVal, field.typeName));
        }
    }
    return instance as T;
}
```

---

## 8. Codegen LLVM — Résumé

### Ce qui est généré dans le binaire

```
Pour chaque @annotation (non @CompileOnly) :
  → Rien de spécial (les annotations sont des données, pas du code)

Pour chaque class/struct avec des annotations ou qui pourrait être réfléchie :
  → TypeDescriptor dans .rodata
  → FieldDescriptor[] dans .rodata
  → MethodDescriptor[] dans .rodata (avec pointeurs vers les fonctions compilées)
  → AnnotationInstance[] dans .rodata

Pour le registre global :
  → @__nexus_type_registry dans .rodata (array de pointeurs vers les TypeDescriptors)

Pour l'accès runtime :
  → Fonctions runtime (en Rust) : nexus_reflect_get_type(), nexus_reflect_get_field_value(), etc.
```

### Taille overhead estimée

Pour un programme avec 20 classes de 5 champs et 5 méthodes chacune :
- 20 TypeDescriptors × ~200 bytes = 4 KB
- 100 FieldDescriptors × ~100 bytes = 10 KB
- 100 MethodDescriptors × ~150 bytes = 15 KB
- Strings (noms, types) = ~5 KB
- **Total : ~35 KB** — négligeable

---

## 9. Limites et Décisions de Design

### Ce qu'on PEUT faire

| Feature | Supporté | Mécanisme |
|---------|----------|-----------|
| Lire annotations au runtime | ✅ | Table .rodata |
| Lister les champs d'une classe | ✅ | FieldDescriptor[] |
| Lister les méthodes | ✅ | MethodDescriptor[] |
| Lire/écrire un champ par nom | ✅ | offset + raw memory access |
| Appeler une méthode par nom | ✅ | function pointer dans le descriptor |
| Instancier par nom de type | ✅ | Constructor pointer dans le registry |
| Scanner les classes par annotation | ✅ | Itérer le registry |
| Passer des fn comme arguments | ✅ | Fat pointer {fn_ptr, context} |
| Closures avec capture | ✅ | Alloc environment struct |

### Ce qu'on NE PEUT PAS faire (v1.0)

| Feature | Raison | Workaround |
|---------|--------|------------|
| Modifier une classe au runtime | Binaire natif, code en .text est immutable | Pas de monkey-patching |
| Ajouter des méthodes dynamiquement | Idem | Utiliser des fn pointers dans un HashMap |
| Proxy dynamique (style Java Proxy) | Complexe, nécessite codegen JIT | Pattern Strategy + interfaces |
| Générer du bytecode au runtime | Pas de VM | — (v2.0 avec JIT) |
| Annotations sur les expressions | Trop granulaire | Annotations sur les déclarations uniquement |

### Type `any`

Pour la réflexion, on a besoin d'un type `any` qui peut contenir n'importe quelle valeur :

```nexus
// any est implémenté comme un tagged union : {type_id: u32, data: ptr}
// Le type_id permet de vérifier le type au runtime avant un cast
```

```llvm
%NexusAny = type { i32, ptr }
; Champ 0 : type_id (même IDs que le type registry)
; Champ 1 : pointeur vers la donnée (boxed)
```

```rust
// Runtime
#[no_mangle]
pub extern "C" fn nexus_any_get_type_id(any: *const NexusAny) -> u32 {
    unsafe { (*any).type_id }
}

#[no_mangle]
pub extern "C" fn nexus_any_cast(any: *const NexusAny, target_type_id: u32) -> *const u8 {
    unsafe {
        if (*any).type_id != target_type_id {
            std::ptr::null() // Cast échoué → retourne null ou throw CastException
        } else {
            (*any).data
        }
    }
}
```

---

## 10. Tests Requis

### Annotations basiques

```nexus
// test: annotation lisible au runtime
annotation Tag { value: string; }

@Tag(value = "hello")
class MyClass {}

function main() : void {
    var info = getType("MyClass");
    var tag = info.getAnnotation("Tag");
    assert(tag != null);
    assert(tag.getString("value") == "hello");
}
```

### Réflexion champs

```nexus
// test: lister et accéder aux champs
struct Point { x: f64, y: f64, }

function main() : void {
    var info = getType("Point");
    assert(info.fields().size() == 2);

    var p = Point { x: 1.0, y: 2.0 };
    var xField = info.getField("x");
    assert(xField.getValue(p) == 1.0);

    xField.setValue(p, 99.0);
    assert(p.x == 99.0);
}
```

### Réflexion méthodes

```nexus
// test: invoquer une méthode par réflexion
class Calculator {
    add(a: i32, b: i32) : i32 { return a + b; }
}

function main() : void {
    var calc = Calculator();
    var info = typeOf(calc);
    var addMethod = info.getMethod("add");

    var args = ArrayList<any>();
    args.add(3);
    args.add(4);
    var result = addMethod.invoke(calc, args);
    assert(result == 7);
}
```

### Scanner par annotation

```nexus
// test: trouver tous les types annotés
annotation Service {}

@Service
class UserService {}

@Service
class OrderService {}

class NotAService {}

function main() : void {
    var services = getTypesWithAnnotation("Service");
    assert(services.size() == 2);
}
```

### Références de fonctions

```nexus
// test: passer et appeler des fn references
function double(x: i32) : i32 { return x * 2; }
function apply(f: fn(i32) : i32, x: i32) : i32 { return f(x); }

function main() : void {
    assert(apply(double, 21) == 42);

    var f: fn(i32) : i32 = double;
    assert(f(10) == 20);

    // Lambda
    var g: fn(i32) : i32 = (x) => x + 1;
    assert(g(10) == 11);

    // Closure
    var multiplier = 5;
    var h: fn(i32) : i32 = (x) => x * multiplier;
    assert(h(10) == 50);
}
```

### Method reference

```nexus
// test: bind d'une méthode à un objet
class Greeter {
    prefix: string;
    constructor(p: string) { this.prefix = p; }
    greet(name: string) : string { return "${this.prefix} ${name}!"; }
}

function main() : void {
    var g = Greeter("Hello");
    var greetFn: fn(string) : string = g.greet;
    assert(greetFn("Alice") == "Hello Alice!");
}
```

---

## 11. Critères de Validation

### Annotations

- [ ] Déclaration `annotation Name { fields }` est parsée et type-checkée
- [ ] Annotations stockées dans les TypeDescriptors au runtime
- [ ] `getAnnotation("Name")` retourne les valeurs des champs
- [ ] `getTypesWithAnnotation("Name")` scanne tout le registre
- [ ] Valeurs par défaut fonctionnent (`nullable: bool = false`)
- [ ] `@CompileOnly` annotations ne sont PAS stockées en runtime

### Réflexion

- [ ] `getType("ClassName")` retourne un TypeInfo valide
- [ ] `typeOf(instance)` retourne le type de l'instance
- [ ] `fields()` liste tous les champs avec noms, types, offsets
- [ ] `methods()` liste toutes les méthodes avec signatures
- [ ] `field.getValue(instance)` lit la valeur d'un champ
- [ ] `field.setValue(instance, value)` écrit la valeur
- [ ] `method.invoke(instance, args)` appelle la méthode
- [ ] `typeInfo.newInstance()` crée une instance via le constructeur

### Fonctions first-class

- [ ] Passer une fonction comme argument fonctionne
- [ ] Stocker une fn dans une variable et l'appeler fonctionne
- [ ] Lambdas sans capture fonctionnent
- [ ] Lambdas avec capture (closures) fonctionnent
- [ ] Method references (`obj.method`) bindent `this`
- [ ] ArrayList<fn(T) : U> fonctionne
- [ ] fn en retour de fonction fonctionne

### Performance

- [ ] La table de métadonnées ajoute < 50 KB au binaire pour un programme moyen
- [ ] `getType("X")` < 1µs (lookup dans le registre)
- [ ] `field.getValue()` < 10ns (accès mémoire direct par offset)
- [ ] `method.invoke()` < 100ns (indirect call)
- [ ] Indirect call via fn ref ≤ 5ns overhead vs direct call

### Prochaine étape → intégrer dans le planning principal
