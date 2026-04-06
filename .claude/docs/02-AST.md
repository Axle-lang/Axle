# 02 — AST (axle_ast)

> **Destinataire** : Agent Claude Code
> **Objectif** : Définir toutes les structures de données de l'AST du langage Axle.
> **Prérequis** : Lexer fonctionnel (01-LEXER)
> **Crate** : `crates/axle_ast/`
> **Layer** : L1 — Domain
> **Dépendances** : `axle_common` uniquement (pas de crates externes)
> **Estimation** : 3-5 jours

---

## SOMMAIRE

1. [Principes de conception](#1-principes-de-conception)
2. [Types Axle (AxleType)](#2-types-axle-axletype)
3. [Programme et NodeId](#3-programme-et-nodeid)
4. [Déclarations](#4-déclarations)
5. [Statements](#5-statements)
6. [Expressions](#6-expressions)
7. [Patterns (match)](#7-patterns-match)
8. [Visitor pattern](#8-visitor-pattern)
9. [Critères de validation](#9-critères-de-validation)

---

## 1. Principes de Conception

### Règles inviolables

1. **Chaque nœud porte un `Span`** — indispensable pour les messages d'erreur avec position source
2. **Les enums sont exhaustifs** — tout construct du langage a exactement un variant, jamais de `_ => todo!()`
3. **L'AST est immuable** — construit par le parser, jamais modifié ensuite (les passes ajoutent des annotations dans `axle_sema`)
4. **Types séparés** — `AxleType` est sa propre hiérarchie, jamais mélangée aux expressions
5. **Box pour la récursion** — expressions récursives utilisent `Box<Expression>` pour éviter les types de taille infinie
6. **NodeId unique** — chaque nœud de déclaration a un `NodeId` pour le cross-référencement dans `TypedProgram`
7. **Option pour les optionnels** — jamais de valeur sentinelle ou de string vide pour représenter l'absence

### Ce crate est L1 — Domain

Il ne doit :
- Importer aucune crate L2+ (lexer, parser, sema, codegen)
- Faire aucun I/O
- N'avoir aucun état global
- Dépendre uniquement de `axle_common`

---

## 2. Types Axle (AxleType)

Représentation d'un type Axle dans l'AST. À ce stade les types ne sont **PAS encore résolus** (pas de type-checking). Le type checker (04-SEMA) remplit les champs `resolved_type` des expressions.

```rust
/// Tous les types possibles dans le système de types Axle.
///
/// Règles de nullabilité :
/// - Les types primitifs (Int, Long, Short, Float, Double, Boolean, Char) ne peuvent JAMAIS être Nullable
/// - String, les types Named, les pointeurs PEUVENT être Nullable
/// - Nullable(Box<Nullable(...)>) est invalide — la sémantique le détecte
///
/// Règles async vs spawn :
/// - Future<T> est produit par `spawn expr` (thread OS)
/// - AsyncFuture<T> est produit par une `async fn` (state machine)
/// Ces deux types ne sont PAS interchangeables.
#[derive(Debug, Clone, PartialEq)]
pub enum AxleType {
    // ─── Primitifs (jamais nullable) ───
    Int,        // 32 bits signé (Java int)
    Long,       // 64 bits signé (Java long)
    Short,      // 16 bits signé (Java short)
    Float,      // 32 bits flottant (Java float)
    Double,     // 64 bits flottant (Java double)
    Boolean,    // true/false (Java boolean)
    Char,       // codepoint Unicode 32 bits (Java char)

    // ─── Types valeur ───
    StringType, // Chaîne immutable (valeur, pas référence)
    Void,       // Type de retour sans valeur

    // ─── Composés ───

    /// ptr<T> — pointeur raw vers T
    Pointer(Box<AxleType>),

    /// T[N] — tableau de taille fixe (N connu à la compilation)
    /// T[]  — tableau dynamique (None = taille dynamique)
    Array {
        element_type: Box<AxleType>,
        size: Option<u64>,
    },

    /// T? — type nullable (T ne doit PAS être un primitif)
    /// Produit par le parser depuis "Type ?"
    Nullable(Box<AxleType>),

    /// (T1, T2, ...) — tuple
    Tuple(Vec<AxleType>),

    /// NomDeType<T1, T2> — struct, class, interface, enum, alias générique
    Named {
        name: String,
        generic_args: Vec<AxleType>,
    },

    /// Future<T> — retourné par `spawn expr` (thread pool natif)
    /// N'est JAMAIS produit par async/await
    Future(Box<AxleType>),

    /// AsyncFuture<T> — retourné par une `async fn` (state machine, I/O-bound)
    /// N'est JAMAIS produit par spawn
    AsyncFuture(Box<AxleType>),

    /// fn(T1, T2) : R — type de fonction (pour les lambdas et callbacks)
    Function {
        params: Vec<AxleType>,
        return_type: Box<AxleType>,
        is_async: bool, // true si async fn
    },

    /// Type inconnu — à inférer (ne survit JAMAIS après axle_sema)
    Inferred,

    /// Placeholder d'erreur — produit quand le parser détecte un type invalide
    /// Ne doit JAMAIS atteindre le codegen
    Error,
}

impl AxleType {
    /// Vrai si le type est `void`.
    pub fn is_void(&self) -> bool { matches!(self, AxleType::Void) }

    /// Vrai si le type est un primitif (non-nullable par définition).
    pub fn is_primitive(&self) -> bool {
        matches!(self, AxleType::Int | AxleType::Long | AxleType::Short
                     | AxleType::Float | AxleType::Double | AxleType::Boolean
                     | AxleType::Char)
    }

    /// Vrai si le type est numérique (entier ou flottant).
    pub fn is_numeric(&self) -> bool {
        matches!(self, AxleType::Int | AxleType::Long | AxleType::Short
                     | AxleType::Float | AxleType::Double)
    }

    /// Vrai si le type est entier (signé).
    pub fn is_integer(&self) -> bool {
        matches!(self, AxleType::Int | AxleType::Long | AxleType::Short)
    }

    /// Vrai si le type est flottant.
    pub fn is_float(&self) -> bool {
        matches!(self, AxleType::Float | AxleType::Double)
    }

    /// Vrai si le type peut être nullable (primitifs ne peuvent pas).
    pub fn can_be_nullable(&self) -> bool {
        !self.is_primitive() && !matches!(self, AxleType::Void | AxleType::Inferred | AxleType::Error)
    }

    /// Vrai si c'est un Future<T> issu de spawn (thread).
    pub fn is_future(&self) -> bool { matches!(self, AxleType::Future(_)) }

    /// Vrai si c'est un AsyncFuture<T> issu d'une async fn.
    pub fn is_async_future(&self) -> bool { matches!(self, AxleType::AsyncFuture(_)) }

    /// Extrait T depuis Future<T>.
    pub fn as_future(&self) -> Option<&AxleType> {
        if let AxleType::Future(inner) = self { Some(inner) } else { None }
    }

    /// Extrait T depuis AsyncFuture<T>.
    pub fn as_async_future(&self) -> Option<&AxleType> {
        if let AxleType::AsyncFuture(inner) = self { Some(inner) } else { None }
    }

    /// Extrait T depuis Nullable(T).
    pub fn inner_nullable(&self) -> Option<&AxleType> {
        if let AxleType::Nullable(inner) = self { Some(inner) } else { None }
    }

    /// Vrai si c'est un pointeur ptr<T>.
    pub fn is_pointer(&self) -> bool { matches!(self, AxleType::Pointer(_)) }
}
```

---

## 3. Programme et NodeId

```rust
use axle_common::Span;
use std::collections::HashMap;

/// Identifiant unique pour chaque nœud de déclaration.
/// Attribué séquentiellement par le parser (commence à 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub u32);

/// Clé pour référencer un nœud d'expression dans TypedProgram.type_map.
/// Combinaison du NodeId de la déclaration parente + position dans l'expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeKey {
    pub node_id: NodeId,
    pub expr_index: u32, // Index séquentiel de l'expression dans la fonction
}

/// Racine de l'AST.
/// Un programme est une liste ordonnée de déclarations top-level.
#[derive(Debug, Clone)]
pub struct Program {
    pub declarations: Vec<Declaration>,
    pub span: Span,
}
```

---

## 4. Déclarations

### Déclaration (nœud racine)

```rust
/// Nœud de déclaration. Peut être top-level ou local (dans un bloc de fonction).
#[derive(Debug, Clone)]
pub struct Declaration {
    pub kind: DeclarationKind,
    pub span: Span,
    pub id: NodeId,
    pub annotations: Vec<Annotation>,  // @Override, @NodeExport, @GPU, etc.
    pub is_export: bool,               // préfixé par `export`
}

#[derive(Debug, Clone)]
pub enum DeclarationKind {
    Function(FunctionDecl),
    Variable(VariableDecl),
    Struct(StructDecl),
    Class(ClassDecl),
    Interface(InterfaceDecl),
    Enum(EnumDecl),
    TypeAlias(TypeAliasDecl),
    Import(ImportDecl),
    ExportList(Vec<String>),           // export { foo, bar };
}
```

### FunctionDecl

```
// Syntaxe Axle :
public int add(int a, int b) { return a + b; }
public void main() throws IOException { }
async void fetchData(String url) { }
synchronized void increment() { }
```

```rust
#[derive(Debug, Clone)]
pub struct FunctionDecl {
    pub name: String,
    pub visibility: Visibility,        // public / private / protected / package
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    pub body: Block,
    pub throws: Vec<String>,           // Noms des types d'exception déclarés
    pub is_async: bool,                // async fn → state machine I/O-bound
    pub is_synchronized: bool,         // synchronized → lock implicite sur this
    pub is_static: bool,               // méthode statique
    pub generic_params: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Visibility {
    Public,
    Private,
    Protected,
    Package,   // Pas de modificateur = visibilité package (Java-style)
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    pub param_type: AxleType,          // Déjà intègre le nullable : int? → Nullable(Int)
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct GenericParam {
    pub name: String,                  // "T", "K", "V"
    pub constraints: Vec<String>,      // ["Comparable", "Serializable"]
    pub span: Span,
}
```

### VariableDecl

```
// Syntaxe Axle (déclaration C++/Java-style) :
int x = 42;
final double PI = 3.14;
shared long counter = 0;
String? name = null;
```

```rust
#[derive(Debug, Clone)]
pub struct VariableDecl {
    pub name: String,
    pub var_type: AxleType,        // TOUJOURS explicite (pas d'inférence en Axle)
    pub initializer: Option<Expression>,
    pub mutability: Mutability,
    pub is_shared: bool,           // accès multi-thread safe requis
    pub is_atomic: bool,           // opérations atomiques
    pub is_volatile: bool,         // pas d'optimisation CPU
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mutability {
    Mutable,   // Par défaut — peut être réassigné
    Final,     // `final` — assigné une seule fois
    Const,     // `const` — constante compile-time, valeur littérale obligatoire
}
```

### StructDecl

```
// Syntaxe Axle :
struct User {
    id: long,
    name: string,
    email: string?,    // nullable field
}
```

```rust
#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub fields: Vec<StructField>,
    pub methods: Vec<FunctionDecl>,    // Méthodes attachées au struct
    pub implements: Vec<String>,       // Interfaces implémentées
    pub generic_params: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub name: String,
    pub field_type: AxleType,
    pub annotations: Vec<Annotation>,
    pub is_shared: bool,
    pub span: Span,
}
```

### ClassDecl

```
// Syntaxe Axle :
class Dog extends Animal implements Serializable {
    String breed;
    constructor(String name, String breed) { super(name); this.breed = breed; }
    void speak() { print("Woof!"); }
    ~destructor() { cleanup(); }
}
```

```rust
#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    pub base_class: Option<String>,    // Héritage simple uniquement
    pub interfaces: Vec<String>,       // Interfaces implémentées
    pub members: Vec<ClassMember>,
    pub generic_params: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ClassMember {
    Field(StructField),
    Method(FunctionDecl),
    Constructor(ConstructorDecl),
    Destructor(Block),                 // ~destructor() { } — appelé par free() ou fin de scope
}

#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    pub params: Vec<Parameter>,
    pub body: Block,
    pub super_args: Option<Vec<Expression>>,  // super(args) — init du parent
    pub span: Span,
}
```

### InterfaceDecl

```
// Syntaxe Axle :
interface Closable {
    void close();
    boolean isOpen();
}
```

```rust
#[derive(Debug, Clone)]
pub struct InterfaceDecl {
    pub name: String,
    pub methods: Vec<InterfaceMethod>,
    pub generic_params: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethod {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    pub throws: Vec<String>,
    pub is_async: bool,
    pub span: Span,
}
```

### EnumDecl

```
// Syntaxe Axle :
enum Direction { North, South, East, West }
enum Result<T, E> { Ok(T), Err(E) }    // Enum algébrique
```

```rust
#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<EnumVariant>,
    pub generic_params: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<AxleType>,         // Vide pour les variants simples, [T] pour Ok(T)
    pub span: Span,
}
```

### ImportDecl

```
// Syntaxe Axle (JavaScript-style) :
import { ArrayList, HashMap } from "std/collections";
import { Thread as T } from "std/thread";
import { processData } from "./module";
```

```rust
#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub items: Vec<ImportItem>,
    pub source: String,                // "std/collections", "./module", "./lib.so"
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ImportItem {
    pub name: String,
    pub alias: Option<String>,         // `as Y` dans `import { X as Y }`
    pub span: Span,
}
```

### TypeAliasDecl

```
// Syntaxe Axle :
type UserId = long;
type Handler = fn(Request, Response) : void;
```

```rust
#[derive(Debug, Clone)]
pub struct TypeAliasDecl {
    pub name: String,
    pub target: AxleType,
    pub span: Span,
}
```

### Annotation

```
// Syntaxe Axle :
@Override
@NodeExport
@GPU(backend="cuda")
@Table(name="users")
```

```rust
#[derive(Debug, Clone)]
pub struct Annotation {
    pub name: String,
    pub args: Vec<AnnotationArg>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AnnotationArg {
    Named { name: String, value: Expression }, // @GPU(backend="cuda")
    Positional(Expression),                    // @GPU("cuda")
}
```

---

## 5. Statements

```rust
#[derive(Debug, Clone)]
pub struct Block {
    pub statements: Vec<Statement>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Statement {
    pub kind: StatementKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StatementKind {
    // ─── Déclaration ───
    VariableDecl(VariableDecl),

    // ─── Expression ───
    /// Expression en tant que statement : foo(), x++, obj.method(), spawn expr
    Expression(Expression),

    // ─── Contrôle ───
    /// return;  ou  return expr;
    Return(Option<Expression>),
    Break,
    Continue,

    // ─── Conditionnels ───
    /// if (cond) { then } [else if / else]
    If {
        condition: Expression,
        then_block: Block,
        else_block: Option<Block>,       // else { ... }
        else_if: Option<Box<Statement>>, // else if (...) { ... } — récursif
    },

    // ─── Boucles ───
    /// for (int i = 0; i < n; i++) { body }
    ForLoop {
        init: Option<Box<Statement>>,    // Déclaration ou expression
        condition: Option<Expression>,
        update: Option<Expression>,
        body: Block,
    },

    /// for (Type item of collection) { body }
    /// "of" = itération sur les VALEURS d'une collection
    ForEach {
        var_type: AxleType,              // Type déclaré de la variable
        variable: String,
        iterable: Expression,
        body: Block,
    },

    /// for (int i in 0..10) { body }
    /// "in" = itération sur les INDICES ou une range
    ForIn {
        var_type: AxleType,
        variable: String,
        range: Expression,               // Souvent un DotDot : 0..10
        body: Block,
    },

    /// while (cond) { body }
    While {
        condition: Expression,
        body: Block,
    },

    /// do { body } while (cond);
    DoWhile {
        body: Block,
        condition: Expression,
    },

    // ─── Switch / Match ───
    /// switch (expr) { case X: ... default: ... }
    Switch {
        value: Expression,
        cases: Vec<SwitchCase>,
        default: Option<Block>,
    },

    /// match (expr) { Pattern => expr, ... } — comme Rust match
    Match {
        value: Expression,
        arms: Vec<MatchArm>,
    },

    // ─── Exceptions ───
    /// throw ExceptionInstance;
    Throw(Expression),

    /// try { ... } catch (Type name) { ... } [finally { ... }]
    TryCatch {
        try_block: Block,
        catches: Vec<CatchClause>,
        finally: Option<Block>,
    },

    /// try (Resource r = init()) { ... }  — try-with-resources (Java-style)
    /// Appelle automatiquement r.close() ou le destructeur en fin de bloc.
    TryResources {
        resources: Vec<ResourceDecl>,
        body: Block,
        catches: Vec<CatchClause>,
        finally: Option<Block>,
    },

    // ─── Mémoire ───
    /// defer stmt; — exécuté en ordre LIFO à la fin du scope courant
    Defer(Box<Statement>),

    /// unset ptr; — marque un pointeur comme invalide (null) sans free
    Unset(String),

    /// free(ptr); — libère la mémoire heap
    Free(Expression),

    // ─── Concurrence ───
    /// synchronized (lockExpr) { body }
    /// Si lockExpr est None, l'objet courant (this) est utilisé comme lock
    Synchronized {
        lock: Option<Expression>,
        body: Block,
    },

    // ─── Blocs ───
    /// Bloc anonyme imbriqué { ... }
    Block(Box<Block>),

    /// Déclaration locale (class/fonction locale)
    Declaration(Box<Declaration>),
}

// ─── Types auxiliaires pour les statements ───

#[derive(Debug, Clone)]
pub struct SwitchCase {
    pub value: Expression,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: MatchBody,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum MatchBody {
    Expression(Expression),  // arm => expr
    Block(Block),            // arm => { ... }
}

#[derive(Debug, Clone)]
pub struct CatchClause {
    pub exception_type: AxleType,
    pub variable_name: String,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ResourceDecl {
    pub name: String,
    pub resource_type: AxleType,
    pub initializer: Expression,
    pub span: Span,
}
```

---

## 6. Expressions

```rust
#[derive(Debug, Clone)]
pub struct Expression {
    pub kind: ExpressionKind,
    pub span: Span,
    /// Type résolu — `None` avant axle_sema, `Some(type)` après.
    /// Le codegen peut supposer que ce champ est `Some` (la sémantique garantit le remplissage).
    pub resolved_type: Option<AxleType>,
}

#[derive(Debug, Clone)]
pub enum ExpressionKind {
    // ─── Littéraux ───
    IntLiteral(i64),
    FloatLiteral(f64),
    StringLiteral(String),             // String sans interpolation
    CharLiteral(char),
    BoolLiteral(bool),
    NullLiteral,                       // null — type à part entière

    /// "Hello ${name}!" — décomposé par le parser
    StringInterpolation(Vec<StringPart>),

    // ─── Identifiants ───
    Identifier(String),
    This,

    // ─── Opérateurs binaires ───
    Binary {
        left: Box<Expression>,
        op: BinaryOp,
        right: Box<Expression>,
    },

    // ─── Opérateurs unaires ───
    Unary {
        op: UnaryOp,
        operand: Box<Expression>,
    },

    // ─── Accès ───
    /// expr.field
    FieldAccess {
        object: Box<Expression>,
        field: String,
    },

    /// expr?.field — safe navigation (retourne null si objet est null)
    SafeFieldAccess {
        object: Box<Expression>,
        field: String,
    },

    /// expr[index]
    IndexAccess {
        object: Box<Expression>,
        index: Box<Expression>,
    },

    // ─── Appels ───
    /// func(args) ou func<T>(args)
    FunctionCall {
        callee: Box<Expression>,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    /// object.method(args) ou object.method<T>(args)
    MethodCall {
        object: Box<Expression>,
        method: String,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    // ─── Allocation ───
    /// malloc<T>(count) → ptr<T>?
    Malloc {
        target_type: AxleType,
        count: Box<Expression>,
    },

    /// new ClassName(args)
    New {
        class_name: String,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    // ─── Concurrence ───

    /// spawn expr — exécute expr dans le thread pool (CPU-bound)
    /// → retourne Future<T> où T est le type de retour de expr
    /// CONTRAINTE : expr doit être un appel à une fonction NON-async
    Spawn(Box<Expression>),

    /// await expr — attend un AsyncFuture<T> (I/O-bound, state machine)
    /// CONTRAINTE : uniquement dans une fonction async
    /// → retourne T (unwrap du AsyncFuture<T>)
    Await(Box<Expression>),

    /// future.get() ou future.get(timeoutMs) — attend un Future<T> de spawn (bloquant)
    /// Différent de await : ceci bloque le thread courant
    FutureGet {
        future: Box<Expression>,
        timeout_ms: Option<Box<Expression>>,  // None = attente infinie
    },

    // ─── Initialisation de structures ───
    /// StructName { field1: val1, field2: val2 }
    StructInit {
        name: String,
        fields: Vec<FieldInit>,
        generic_args: Vec<AxleType>,
    },

    /// [expr1, expr2, ...] — tableau
    ArrayInit(Vec<Expression>),

    /// (expr1, expr2) — tuple
    TupleInit(Vec<Expression>),

    // ─── Pointeurs ───
    /// &expr — adresse de (produit ptr<T>)
    AddressOf(Box<Expression>),

    /// *expr — déréférence (T depuis ptr<T>)
    Dereference(Box<Expression>),

    // ─── Type operations ───
    /// expr as Type — cast explicite
    Cast {
        expr: Box<Expression>,
        target_type: AxleType,
    },

    /// expr is Type — vérification de type (retourne boolean)
    TypeCheck {
        expr: Box<Expression>,
        check_type: AxleType,
    },

    // ─── Ternaire ───
    /// cond ? then_expr : else_expr
    Ternary {
        condition: Box<Expression>,
        then_expr: Box<Expression>,
        else_expr: Box<Expression>,
    },

    // ─── Lambda ───
    /// (params) => expr  ou  (params) => { block }
    Lambda {
        params: Vec<LambdaParam>,
        body: LambdaBody,
        is_async: bool,                // async (x) => await fetchData(x)
    },

    // ─── Pattern matching (expression) ───
    /// match value { arm1, arm2, ... }
    Match {
        value: Box<Expression>,
        arms: Vec<MatchArm>,
    },

    // ─── Assignation ───
    /// target = value
    Assignment {
        target: Box<Expression>,
        value: Box<Expression>,
    },

    /// target += value (et autres compound)
    CompoundAssignment {
        target: Box<Expression>,
        op: BinaryOp,
        value: Box<Expression>,
    },

    // ─── Incrémentation / Décrémentation ───
    PostIncrement(Box<Expression>),    // expr++
    PostDecrement(Box<Expression>),    // expr--
    PreIncrement(Box<Expression>),     // ++expr
    PreDecrement(Box<Expression>),     // --expr

    // ─── Range ───
    /// 0..10 — range exclusive (utilisé dans for-in et les collections)
    Range {
        start: Box<Expression>,
        end: Box<Expression>,
    },

    // ─── Placeholder d'erreur ───
    /// Inséré par le parser lors d'une erreur — ne doit JAMAIS atteindre le codegen
    Error,
}
```

### Types auxiliaires des expressions

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum BinaryOp {
    // Arithmétique
    Add, Sub, Mul, Div, Mod,
    // Comparaison
    Eq, NotEq, Less, LessEq, Greater, GreaterEq,
    // Logique
    And, Or,
    // Bit-à-bit
    BitAnd, BitOr, BitXor, ShiftLeft, ShiftRight,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UnaryOp {
    Negate,     // -x
    LogicalNot, // !x
    BitNot,     // ~x
}

#[derive(Debug, Clone)]
pub struct FieldInit {
    pub name: String,
    pub value: Expression,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StringPart {
    Literal(String),
    Expression(Expression),
}

#[derive(Debug, Clone)]
pub struct LambdaParam {
    pub name: String,
    pub param_type: Option<AxleType>,  // Optionnel si inférable depuis le contexte
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum LambdaBody {
    Expression(Box<Expression>),
    Block(Block),
}
```

---

## 7. Patterns (match)

```rust
#[derive(Debug, Clone)]
pub enum Pattern {
    /// Ok(value) ou Err(error) — variant d'un enum algébrique
    Variant {
        name: String,
        bindings: Vec<String>,         // noms des variables bindées
    },

    /// Littéral : 42, "hello", true, null
    Literal(Expression),

    /// Variable binding : x — matche tout et bind à x
    Binding(String),

    /// Wildcard : _ — matche tout, ne bind pas
    Wildcard,
}
```

---

## 8. Visitor Pattern

Le trait `AstVisitor` permet de traverser l'AST sans le modifier.
Il est implémenté par chaque passe du compilateur (sema, safety, codegen).

```rust
/// Trait Visitor pour traverser l'AST.
/// Les méthodes ont des implémentations par défaut vides.
/// Une implémentation concrète n'override que les méthodes qui l'intéressent.
pub trait AstVisitor {
    fn visit_program(&mut self, program: &Program) {
        walk_program(self, program);
    }
    fn visit_declaration(&mut self, decl: &Declaration) {
        walk_declaration(self, decl);
    }
    fn visit_function(&mut self, func: &FunctionDecl) {
        walk_function(self, func);
    }
    fn visit_class(&mut self, class: &ClassDecl) {
        walk_class(self, class);
    }
    fn visit_struct(&mut self, strct: &StructDecl) {
        walk_struct(self, strct);
    }
    fn visit_interface(&mut self, iface: &InterfaceDecl) {
        walk_interface(self, iface);
    }
    fn visit_statement(&mut self, stmt: &Statement) {
        walk_statement(self, stmt);
    }
    fn visit_expression(&mut self, expr: &Expression) {
        walk_expression(self, expr);
    }
    fn visit_type(&mut self, ty: &AxleType) {
        let _ = ty; // Leaf node, pas de descente
    }
    fn visit_block(&mut self, block: &Block) {
        walk_block(self, block);
    }
}

/// Walk functions — descente récursive dans les enfants.
/// Appellent visit_* sur chaque enfant.

pub fn walk_program(v: &mut dyn AstVisitor, prog: &Program) {
    for decl in &prog.declarations {
        v.visit_declaration(decl);
    }
}

pub fn walk_declaration(v: &mut dyn AstVisitor, decl: &Declaration) {
    match &decl.kind {
        DeclarationKind::Function(f)  => v.visit_function(f),
        DeclarationKind::Class(c)     => v.visit_class(c),
        DeclarationKind::Struct(s)    => v.visit_struct(s),
        DeclarationKind::Interface(i) => v.visit_interface(i),
        DeclarationKind::Variable(var) => {
            v.visit_type(&var.var_type);
            if let Some(init) = &var.initializer {
                v.visit_expression(init);
            }
        }
        DeclarationKind::Enum(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Import(_)
        | DeclarationKind::ExportList(_) => {}
    }
}

pub fn walk_function(v: &mut dyn AstVisitor, func: &FunctionDecl) {
    for param in &func.params {
        v.visit_type(&param.param_type);
    }
    v.visit_type(&func.return_type);
    v.visit_block(&func.body);
}

pub fn walk_block(v: &mut dyn AstVisitor, block: &Block) {
    for stmt in &block.statements {
        v.visit_statement(stmt);
    }
}

pub fn walk_statement(v: &mut dyn AstVisitor, stmt: &Statement) {
    match &stmt.kind {
        StatementKind::Expression(e) => v.visit_expression(e),
        StatementKind::Return(Some(e)) => v.visit_expression(e),
        StatementKind::Return(None) => {}
        StatementKind::If { condition, then_block, else_block, else_if } => {
            v.visit_expression(condition);
            v.visit_block(then_block);
            if let Some(b) = else_block { v.visit_block(b); }
            if let Some(s) = else_if { v.visit_statement(s); }
        }
        StatementKind::ForLoop { init, condition, update, body } => {
            if let Some(s) = init { v.visit_statement(s); }
            if let Some(e) = condition { v.visit_expression(e); }
            if let Some(e) = update { v.visit_expression(e); }
            v.visit_block(body);
        }
        StatementKind::ForEach { iterable, body, .. }
        | StatementKind::ForIn { range: iterable, body, .. } => {
            v.visit_expression(iterable);
            v.visit_block(body);
        }
        StatementKind::While { condition, body } => {
            v.visit_expression(condition);
            v.visit_block(body);
        }
        StatementKind::DoWhile { body, condition } => {
            v.visit_block(body);
            v.visit_expression(condition);
        }
        StatementKind::TryCatch { try_block, catches, finally } => {
            v.visit_block(try_block);
            for c in catches { v.visit_block(&c.body); }
            if let Some(f) = finally { v.visit_block(f); }
        }
        StatementKind::Throw(e) | StatementKind::Free(e) => {
            v.visit_expression(e);
        }
        StatementKind::Defer(s) => v.visit_statement(s),
        StatementKind::Synchronized { lock, body } => {
            if let Some(e) = lock { v.visit_expression(e); }
            v.visit_block(body);
        }
        StatementKind::VariableDecl(var) => {
            v.visit_type(&var.var_type);
            if let Some(init) = &var.initializer { v.visit_expression(init); }
        }
        StatementKind::Block(b) => v.visit_block(b),
        StatementKind::Declaration(d) => v.visit_declaration(d),
        StatementKind::Unset(_) | StatementKind::Break | StatementKind::Continue => {}
        StatementKind::Switch { value, cases, default } => {
            v.visit_expression(value);
            for c in cases {
                v.visit_expression(&c.value);
                v.visit_block(&c.body);
            }
            if let Some(d) = default { v.visit_block(d); }
        }
        StatementKind::Match { value, arms } => {
            v.visit_expression(value);
            for arm in arms {
                match &arm.body {
                    MatchBody::Expression(e) => v.visit_expression(e),
                    MatchBody::Block(b) => v.visit_block(b),
                }
            }
        }
        StatementKind::TryResources { resources, body, catches, finally } => {
            for r in resources { v.visit_expression(&r.initializer); }
            v.visit_block(body);
            for c in catches { v.visit_block(&c.body); }
            if let Some(f) = finally { v.visit_block(f); }
        }
    }
}

pub fn walk_expression(v: &mut dyn AstVisitor, expr: &Expression) {
    match &expr.kind {
        ExpressionKind::Binary { left, right, .. } => {
            v.visit_expression(left);
            v.visit_expression(right);
        }
        ExpressionKind::Unary { operand, .. } => v.visit_expression(operand),
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => v.visit_expression(object),
        ExpressionKind::IndexAccess { object, index } => {
            v.visit_expression(object);
            v.visit_expression(index);
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            v.visit_expression(callee);
            for a in args { v.visit_expression(a); }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            v.visit_expression(object);
            for a in args { v.visit_expression(a); }
        }
        ExpressionKind::Spawn(e)
        | ExpressionKind::Await(e)
        | ExpressionKind::AddressOf(e)
        | ExpressionKind::Dereference(e)
        | ExpressionKind::PostIncrement(e)
        | ExpressionKind::PostDecrement(e)
        | ExpressionKind::PreIncrement(e)
        | ExpressionKind::PreDecrement(e) => v.visit_expression(e),
        ExpressionKind::FutureGet { future, timeout_ms } => {
            v.visit_expression(future);
            if let Some(t) = timeout_ms { v.visit_expression(t); }
        }
        ExpressionKind::Malloc { count, .. } => v.visit_expression(count),
        ExpressionKind::New { args, .. } => { for a in args { v.visit_expression(a); } }
        ExpressionKind::Assignment { target, value }
        | ExpressionKind::CompoundAssignment { target, value, .. } => {
            v.visit_expression(target);
            v.visit_expression(value);
        }
        ExpressionKind::Cast { expr, .. }
        | ExpressionKind::TypeCheck { expr, .. } => v.visit_expression(expr),
        ExpressionKind::Ternary { condition, then_expr, else_expr } => {
            v.visit_expression(condition);
            v.visit_expression(then_expr);
            v.visit_expression(else_expr);
        }
        ExpressionKind::Lambda { body, .. } => {
            match body {
                LambdaBody::Expression(e) => v.visit_expression(e),
                LambdaBody::Block(b) => v.visit_block(b),
            }
        }
        ExpressionKind::Range { start, end } => {
            v.visit_expression(start);
            v.visit_expression(end);
        }
        ExpressionKind::StructInit { fields, .. } => {
            for f in fields { v.visit_expression(&f.value); }
        }
        ExpressionKind::ArrayInit(elems)
        | ExpressionKind::TupleInit(elems) => {
            for e in elems { v.visit_expression(e); }
        }
        ExpressionKind::StringInterpolation(parts) => {
            for p in parts {
                if let StringPart::Expression(e) = p { v.visit_expression(e); }
            }
        }
        ExpressionKind::Match { value, arms } => {
            v.visit_expression(value);
            for arm in arms {
                match &arm.body {
                    MatchBody::Expression(e) => v.visit_expression(e),
                    MatchBody::Block(b) => v.visit_block(b),
                }
            }
        }
        // Leaf nodes (pas d'enfants)
        ExpressionKind::IntLiteral(_)
        | ExpressionKind::FloatLiteral(_)
        | ExpressionKind::StringLiteral(_)
        | ExpressionKind::CharLiteral(_)
        | ExpressionKind::BoolLiteral(_)
        | ExpressionKind::NullLiteral
        | ExpressionKind::Identifier(_)
        | ExpressionKind::This
        | ExpressionKind::Error => {}
    }
}

pub fn walk_class(v: &mut dyn AstVisitor, class: &ClassDecl) {
    for member in &class.members {
        match member {
            ClassMember::Method(f)      => v.visit_function(f),
            ClassMember::Constructor(c) => v.visit_block(&c.body),
            ClassMember::Destructor(b)  => v.visit_block(b),
            ClassMember::Field(f)       => v.visit_type(&f.field_type),
        }
    }
}

pub fn walk_struct(v: &mut dyn AstVisitor, strct: &StructDecl) {
    for field in &strct.fields { v.visit_type(&field.field_type); }
    for method in &strct.methods { v.visit_function(method); }
}

pub fn walk_interface(v: &mut dyn AstVisitor, iface: &InterfaceDecl) {
    for method in &iface.methods {
        for param in &method.params { v.visit_type(&param.param_type); }
        v.visit_type(&method.return_type);
    }
}
```

---

## 9. Critères de Validation

- [ ] Tous les nœuds AST compilent sans erreur
- [ ] Le trait `AstVisitor` est implémentable et les walk_* descendent correctement
- [ ] `AxleType` couvre tous les types du langage (primitifs Java-style, nullable, Future, AsyncFuture)
- [ ] `Future<T>` (spawn) et `AsyncFuture<T>` (async fn) sont deux variants distincts
- [ ] `Mutability` distingue Mutable, Final et Const
- [ ] `ForEach` (of) et `ForIn` (in) sont deux variants distincts
- [ ] Chaque nœud porte un `Span`
- [ ] Les nœuds récursifs utilisent `Box<>`
- [ ] Le crate ne dépend d'aucune crate L2+
- [ ] Tests : construction manuelle de quelques ASTs et traversal via Visitor

**Prochaine étape** → [03-PARSER.md](03-PARSER.md)
