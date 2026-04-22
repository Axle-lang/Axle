# 02 — AST (axle_ast)

> **Destinataire** : Agent Claude Code
> **Objectif** : Définir toutes les structures de données de l'AST du langage Axle.
> **Prérequis** : Lexer fonctionnel (01-LEXER)
> **Crate** : `crates/axle_ast/`
> **Layer** : L1 — Domain
> **Dépendances** : `axle_common` uniquement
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

1. **Chaque nœud porte un `Span`** — indispensable pour les messages d'erreur
2. **Les enums sont exhaustifs** — tout construct a exactement un variant, jamais de `_ => todo!()`
3. **L'AST est immuable** — construit par le parser, jamais modifié après (les passes annotent dans `axle_sema`)
4. **Types séparés** — `AxleType` est sa propre hiérarchie, jamais mélangée aux expressions
5. **Box pour la récursion** — expressions récursives utilisent `Box<Expression>`
6. **NodeId unique** — chaque nœud de déclaration a un `NodeId` pour le cross-référencement
7. **Option pour les optionnels** — jamais de sentinelle ou de string vide

### Ce crate est L1 — Domain

Il ne doit :
- Importer aucune crate L2+ (lexer, parser, sema, codegen)
- Faire aucun I/O
- N'avoir aucun état global
- Dépendre uniquement de `axle_common`

---

## 2. Types Axle (AxleType)

```rust
/// Tous les types possibles dans le système de types Axle.
///
/// Règles de nullabilité :
/// - Primitifs (I8, I16, I32, I64, F32, F64, Boolean, Char) → JAMAIS Nullable
/// - StringType, Named, Pointer → PEUVENT être Nullable
/// - Nullable(Box<Nullable(...)>) est invalide — axle_sema le détecte
///
/// Règles async vs spawn :
/// - Future<T>      → produit par `spawn expr` (thread OS)
/// - AsyncFuture<T> → produit par une `async fn` (state machine)
/// Ces deux types ne sont PAS interchangeables.
///
/// StringType :
/// - string est un OBJET (surcouche de char[]), pas un primitif scalaire
/// - Représentation mémoire : struct { ptr<i8> data, i64 length }
/// - Peut être Nullable (string | null = objet nullable)
/// - is_primitive() retourne false pour StringType
#[derive(Debug, Clone, PartialEq)]
pub enum AxleType {
    // ─── Primitifs scalaires (jamais nullable) ───
    I8,         // 8 bits signé   → i8 LLVM
    I16,        // 16 bits signé  → i16 LLVM
    I32,        // 32 bits signé  → i32 LLVM (par défaut)
    I64,        // 64 bits signé  → i64 LLVM
    F32,        // 32 bits float  → f32 LLVM
    F64,        // 64 bits double → f64 LLVM (par défaut)
    Boolean,    // true/false     → i1 LLVM (1 byte mémoire)
    Char,       // codepoint Unicode 32 bits → i32 LLVM

    // ─── Types valeur spéciaux ───
    StringType, // Objet string — struct { ptr<i8>, i64 } — peut être Nullable
    Void,       // Type de retour sans valeur

    // ─── Composés ───

    /// ptr<T> — pointeur raw vers T (nullable par nature)
    Pointer(Box<AxleType>),

    /// T[N] — tableau statique (N connu à la compilation)
    /// T[]  — tableau dynamique (size = None)
    Array {
        element_type: Box<AxleType>,
        size: Option<u64>,
    },

    /// T | null — type nullable (T ne doit PAS être un primitif scalaire)
    /// Produit par le parser depuis "Type | null"
    Nullable(Box<AxleType>),

    /// (T1, T2, ...) — tuple
    Tuple(Vec<AxleType>),

    /// NomDeType<T1, T2> — struct, class, interface, enum, alias générique
    Named {
        name: String,
        generic_args: Vec<AxleType>,
    },

    /// Future<T> — retourné par `spawn expr` (thread pool, CPU-bound)
    /// N'est JAMAIS produit par async/await
    Future(Box<AxleType>),

    /// AsyncFuture<T> — retourné par une `async fn` (state machine, I/O-bound)
    /// N'est JAMAIS produit par spawn
    AsyncFuture(Box<AxleType>),

    /// fn(T1, T2) : R — type de fonction (lambdas, callbacks, WorkerFn)
    Function {
        params: Vec<AxleType>,
        return_type: Box<AxleType>,
        is_async: bool,
    },

    /// Inconnu — ne survit JAMAIS après axle_sema
    Inferred,

    /// Placeholder d'erreur — produit quand le parser détecte un type invalide
    /// Ne doit JAMAIS atteindre le codegen
    Error,
}

impl AxleType {
    pub fn is_void(&self) -> bool {
        matches!(self, AxleType::Void)
    }

    /// Vrai pour les 8 primitifs scalaires (pas StringType).
    pub fn is_primitive(&self) -> bool {
        matches!(self,
            AxleType::I8 | AxleType::I16 | AxleType::I32 | AxleType::I64
            | AxleType::F32 | AxleType::F64
            | AxleType::Boolean | AxleType::Char
        )
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self,
            AxleType::I8 | AxleType::I16 | AxleType::I32 | AxleType::I64
            | AxleType::F32 | AxleType::F64
        )
    }

    pub fn is_integer(&self) -> bool {
        matches!(self, AxleType::I8 | AxleType::I16 | AxleType::I32 | AxleType::I64)
    }

    pub fn is_float(&self) -> bool {
        matches!(self, AxleType::Float | AxleType::Double)
    }

    /// Vrai si le type peut être null.
    /// Les primitifs scalaires ne peuvent jamais être null.
    /// StringType peut être nullable (string? user = null).
    pub fn can_be_nullable(&self) -> bool {
        !self.is_primitive()
            && !matches!(self, AxleType::Void | AxleType::Inferred | AxleType::Error)
    }

    pub fn is_pointer(&self) -> bool { matches!(self, AxleType::Pointer(_)) }
    pub fn is_future(&self) -> bool { matches!(self, AxleType::Future(_)) }
    pub fn is_async_future(&self) -> bool { matches!(self, AxleType::AsyncFuture(_)) }

    pub fn inner_nullable(&self) -> Option<&AxleType> {
        if let AxleType::Nullable(inner) = self { Some(inner) } else { None }
    }
    pub fn as_future(&self) -> Option<&AxleType> {
        if let AxleType::Future(inner) = self { Some(inner) } else { None }
    }
    pub fn as_async_future(&self) -> Option<&AxleType> {
        if let AxleType::AsyncFuture(inner) = self { Some(inner) } else { None }
    }
}
```

---

## 3. Programme et NodeId

```rust
use axle_common::Span;

/// Identifiant unique pour chaque nœud de déclaration.
/// Attribué séquentiellement par le parser (commence à 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub u32);

/// Clé pour référencer un nœud d'expression (usage historique ; le
/// type résolu vit désormais directement sur `HirExpr.ty`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeKey {
    pub node_id:    NodeId,
    pub expr_index: u32,   // Index séquentiel de l'expression dans la fonction
}

/// Racine de l'AST. Un programme = liste ordonnée de déclarations top-level.
#[derive(Debug, Clone)]
pub struct Program {
    pub declarations: Vec<Declaration>,
    pub span: Span,
}
```

---

## 4. Déclarations

### Declaration

```rust
#[derive(Debug, Clone)]
pub struct Declaration {
    pub kind:        DeclarationKind,
    pub span:        Span,
    pub id:          NodeId,
    pub annotations: Vec<Annotation>, // @override, @NodeExport, @GPU, etc.
    pub is_export:   bool,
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
    ExportList(Vec<String>),
}
```

### FunctionDecl

Syntaxe canonique :
```axle
// [modificateurs] ReturnType name(Type param, ...) [throws X] { body }
public int add(int a, int b) { return a + b; }
public async string fetchUser(long id) { return await http.get("/users/${id}"); }
public static int getValue() throws IOException { return 42; }
inline int square(int x) { return x * x; }
```

```rust
#[derive(Debug, Clone)]
pub struct FunctionDecl {
    pub name:            String,
    pub visibility:      Visibility,
    pub params:          Vec<Parameter>,
    pub return_type:     AxleType,
    pub body:            Block,
    pub throws:          Vec<String>,       // Types d'exception déclarés sur la signature
    pub is_async:        bool,              // async → state machine I/O-bound
    pub is_synchronized: bool,             // synchronized → lock implicite sur this
    pub is_static:       bool,
    pub is_inline:       bool,             // hint d'inlining
    pub generic_params:  Vec<GenericParam>,
    pub span:            Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Visibility {
    Public,
    Private,
    Protected,
    Package,   // Pas de modificateur — visibilité package (Java-style)
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name:       String,
    pub param_type: AxleType,         // Intègre le nullable : User? → Nullable(Named("User"))
    pub ownership:  OwnershipKind,    // NEW: default/mut/own/shared
    pub span:       Span,
}

/// Ownership qualifier for function parameters (NEW section).
/// Controls how the parameter is passed and what happens after the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipKind {
    /// Default: borrowed read-only. Object exists after function call.
    /// Syntax: fn process(user: User)
    Borrowed,
    
    /// Mutable borrow: can modify but object exists after.
    /// Syntax: fn process(user: mut<User>)
    Mutable,
    
    /// Owned/moved: function consumes the object, cannot use after.
    /// Syntax: fn delete(user: own<User>)
    Owned,
    
    /// Shared/refcount: auto-wrapped for collections, thread-safe.
    /// Syntax: cache.users.add(user) - implicit shared<User>
    Shared,
}

#[derive(Debug, Clone)]
pub struct GenericParam {
    pub name:        String,           // "T", "K", "V"
    pub constraints: Vec<String>,      // ["Comparable", "Serializable"]
    pub span:        Span,
}
```

### VariableDecl

Syntaxe canonique :
```axle
// [modificateurs] Type name [= initializer];
int x = 42;
final int MAX = 100;
const double PI = 3.14159;
shared long counter = 0;
atomic int requests = 0;
volatile boolean stop = false;
User? user = null;
```

```rust
#[derive(Debug, Clone)]
pub struct VariableDecl {
    pub name:        String,
    pub var_type:    AxleType,              // Toujours explicite — pas d'inférence
    pub initializer: Option<Expression>,
    pub mutability:  Mutability,
    pub is_shared:   bool,
    pub is_atomic:   bool,
    pub is_volatile: bool,
    pub is_static:   bool,
    pub visibility:  Visibility,
    pub span:        Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mutability {
    Mutable,  // Par défaut — peut être réassigné
    Final,    // `final` — assigné une seule fois (immutable binding)
    Const,    // `const` — constante compile-time, valeur littérale obligatoire
}
```

### StructDecl

Syntaxe canonique :
```axle
struct TaskStats {
    long   totalRun;
    long   totalFailed;
    double avgDurationMs;
}
```

```rust
#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name:           String,
    pub fields:         Vec<StructField>,
    pub methods:        Vec<FunctionDecl>,
    pub implements:     Vec<String>,
    pub generic_params: Vec<GenericParam>,
    pub span:           Span,
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub name:        String,
    pub field_type:  AxleType,
    pub annotations: Vec<Annotation>,
    pub span:        Span,
}
```

### ClassDecl

Syntaxe canonique :
```axle
class Task implements Executable, Serializable {
    declare private TaskId id;
    declare private volatile boolean running;
    declare private static atomic long nextId = 0;

    constructor(string name, Priority priority) { ... }

    public boolean execute() throws TaskException { ... }

    ~() { /* destructeur RAII */ }
}
```

```rust
#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name:           String,
    pub base_class:     Option<String>,    // Héritage simple uniquement
    pub interfaces:     Vec<String>,
    pub members:        Vec<ClassMember>,
    pub generic_params: Vec<GenericParam>,
    pub is_abstract:    bool,
    pub span:           Span,
}

#[derive(Debug, Clone)]
pub enum ClassMember {
    Field(ClassField),
    Method(FunctionDecl),
    Constructor(ConstructorDecl),
    Destructor(Block),                     // ~() { } — appelé en fin de scope
}

/// Field déclaré avec `declare` — obligatoire dans les classes.
/// declare [modificateurs] Type name [= valeur];
#[derive(Debug, Clone)]
pub struct ClassField {
    pub name:        String,
    pub field_type:  AxleType,
    pub visibility:  Visibility,
    pub is_static:   bool,
    pub is_final:    bool,
    pub is_volatile: bool,
    pub is_atomic:   bool,
    pub initializer: Option<Expression>,  // Pour les fields statiques initialisés inline
    pub annotations: Vec<Annotation>,
    pub span:        Span,
}

#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    pub params:     Vec<Parameter>,
    pub body:       Block,
    pub super_args: Option<Vec<Expression>>,  // super(args) — init du parent
    pub span:       Span,
}
```

### InterfaceDecl

Syntaxe canonique :
```axle
interface Executable {
    boolean execute() throws TaskException;
    string  getName();
    TaskId  getId();
}

interface Comparable<T> {
    int     compareTo(T other);
    boolean equals(T other);
}
```

```rust
#[derive(Debug, Clone)]
pub struct InterfaceDecl {
    pub name:           String,
    pub methods:        Vec<InterfaceMethod>,
    pub generic_params: Vec<GenericParam>,
    pub span:           Span,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethod {
    pub name:        String,
    pub params:      Vec<Parameter>,
    pub return_type: AxleType,
    pub throws:      Vec<String>,
    pub is_async:    bool,
    pub span:        Span,
}
```

### EnumDecl

Syntaxe canonique :
```axle
enum Priority { Low, Medium, High, Critical }

enum TaskStatus {
    Pending,
    Running,
    Done,
    Failed(message: string)   // Variant avec payload
}

enum Result<T> {
    Ok(value: T),
    Err(message: string)
}
```

```rust
#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name:           String,
    pub variants:       Vec<EnumVariant>,
    pub generic_params: Vec<GenericParam>,
    pub span:           Span,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name:   String,
    pub fields: Vec<EnumVariantField>,   // Vide = variant simple, non-vide = payload
    pub span:   Span,
}

#[derive(Debug, Clone)]
pub struct EnumVariantField {
    pub name:       String,              // "message", "value"
    pub field_type: AxleType,
    pub span:       Span,
}
```

### ImportDecl

```axle
import { ArrayList, HashMap }        from "std/collections";
import { Thread as T }               from "std/thread";
import { nativeFunc }                from "./libcustom.so";
```

```rust
#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub items:  Vec<ImportItem>,
    pub source: String,   // "std/collections", "./module", "./lib.so"
    pub span:   Span,
}

#[derive(Debug, Clone)]
pub struct ImportItem {
    pub name:  String,
    pub alias: Option<String>,   // `as Y` dans `import { X as Y }`
    pub span:  Span,
}
```

### TypeAliasDecl

```axle
type TaskId   = long;
type WorkerFn = (string) => boolean;
```

```rust
#[derive(Debug, Clone)]
pub struct TypeAliasDecl {
    pub name:   String,
    pub target: AxleType,
    pub span:   Span,
}
```

### Annotation

```axle
@override
@NodeExport
@GPU(backend = "cuda")
@Table(name = "users")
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
    Named     { name: String, value: Expression },
    Positional(Expression),
}
```

---

## 5. Statements

```rust
#[derive(Debug, Clone)]
pub struct Block {
    pub statements: Vec<Statement>,
    pub span:       Span,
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
    Expression(Expression),

    // ─── Contrôle ───
    Return(Option<Expression>),
    Break,
    Continue,

    // ─── Conditionnels ───
    If {
        condition:  Expression,
        then_block: Block,
        else_block: Option<Block>,
        else_if:    Option<Box<Statement>>,
    },

    // ─── Boucles ───
    /// for (int i = 0; i < n; i++) — C-style classique
    ForLoop {
        init:      Option<Box<Statement>>,
        condition: Option<Expression>,
        update:    Option<Expression>,
        body:      Block,
    },

    /// for (Task t of tasks) — itération sur les valeurs d'une collection
    ForEach {
        var_type: AxleType,
        variable: String,
        iterable: Expression,
        body:     Block,
    },

    /// for (int i in 0..10) — itération sur un range ou un indice
    ForIn {
        var_type: AxleType,
        variable: String,
        range:    Expression,
        body:     Block,
    },

    While   { condition: Expression, body: Block },
    DoWhile { body: Block, condition: Expression },

    // ─── Switch / Match ───
    Switch {
        value:   Expression,
        cases:   Vec<SwitchCase>,
        default: Option<Block>,
    },

    Match {
        value: Expression,
        arms:  Vec<MatchArm>,
    },

    // ─── Exceptions ───
    Throw(Expression),

    TryCatch {
        try_block: Block,
        catches:   Vec<CatchClause>,
        finally:   Option<Block>,
    },

    // ─── Mémoire ───
    /// defer stmt; — exécuté en ordre LIFO à la fin du scope
    Defer(Box<Statement>),

    /// unset ptr; — marque un pointeur comme invalide sans free
    Unset(String),

    /// free(ptr);
    Free(Expression),

    // ─── Concurrence ───
    /// synchronized (lockExpr) { body }
    Synchronized {
        lock: Option<Expression>,   // None = lock sur this
        body: Block,
    },

    // ─── Blocs ───
    Block(Box<Block>),
    Declaration(Box<Declaration>),
}

#[derive(Debug, Clone)]
pub struct SwitchCase {
    pub value: Expression,
    pub body:  Block,
    pub span:  Span,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body:    MatchBody,
    pub span:    Span,
}

#[derive(Debug, Clone)]
pub enum MatchBody {
    Expression(Expression),
    Block(Block),
}

#[derive(Debug, Clone)]
pub struct CatchClause {
    pub exception_type: AxleType,
    pub variable_name:  String,
    pub body:           Block,
    pub span:           Span,
}
```

---

## 6. Expressions

```rust
#[derive(Debug, Clone)]
pub struct Expression {
    pub kind:          ExpressionKind,
    pub span:          Span,
    /// None avant axle_sema, Some après.
    /// Le codegen peut supposer que ce champ est Some.
    pub resolved_type: Option<AxleType>,
}

#[derive(Debug, Clone)]
pub enum ExpressionKind {
    // ─── Littéraux ───
    IntLiteral(i64),
    FloatLiteral(f64),
    StringLiteral(String),
    CharLiteral(char),
    BoolLiteral(bool),
    NullLiteral,

    /// "Hello ${name}!" — décomposé par le parser
    StringInterpolation(Vec<StringPart>),

    // ─── Identifiants ───
    Identifier(String),
    This,

    // ─── Opérateurs binaires ───
    Binary {
        left:  Box<Expression>,
        op:    BinaryOp,
        right: Box<Expression>,
    },

    // ─── Opérateurs unaires ───
    Unary {
        op:      UnaryOp,
        operand: Box<Expression>,
    },

    // ─── Accès ───
    FieldAccess     { object: Box<Expression>, field: String },
    SafeFieldAccess { object: Box<Expression>, field: String },
    IndexAccess     { object: Box<Expression>, index: Box<Expression> },

    // ─── Appels ───
    FunctionCall {
        callee:       Box<Expression>,
        args:         Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    MethodCall {
        object:       Box<Expression>,
        method:       String,
        args:         Vec<Expression>,
        generic_args: Vec<AxleType>,
        is_safe:      bool,   // obj?.method()
    },

    // ─── Affectation ───
    Assignment         { target: Box<Expression>, value: Box<Expression> },
    CompoundAssignment { target: Box<Expression>, op: BinaryOp, value: Box<Expression> },

    // ─── Incrémentation ───
    PostIncrement(Box<Expression>),
    PostDecrement(Box<Expression>),
    PreIncrement(Box<Expression>),
    PreDecrement(Box<Expression>),

    // ─── Concurrence ───
    /// spawn expr — soumet au thread pool, retourne Future<T>
    Spawn(Box<Expression>),

    /// await expr — attend un AsyncFuture<T> (uniquement dans async fn)
    Await(Box<Expression>),

    /// future.get() ou future.get(timeoutMs)
    FutureGet {
        future:     Box<Expression>,
        timeout_ms: Option<Box<Expression>>,
    },

    // ─── Mémoire ───
    /// malloc<T>(count) — alloue count éléments de type T sur le heap
    Malloc { element_type: AxleType, count: Box<Expression> },

    /// new ClassName(args) — alloue et initialise un objet
    New {
        class_name:   String,
        args:         Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    /// Arena allocation (compiler-inserted, NEW in ownership system)
    /// Compiled from `new` in arena context to arena.allocate(sizeof(T))
    /// NOT user-written; produced by codegen pass during arena transformation
    ArenaAllocate {
        class_name:   String,
        args:         Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    /// Refcount increment (compiler-inserted, NEW in ownership system)
    /// Compiled when object is stored in collection or passed as shared<T>
    RefcountIncrement(Box<Expression>),

    /// Refcount decrement (compiler-inserted, NEW in ownership system)
    /// Compiled at scope end for shared<T> objects or collection removal
    RefcountDecrement(Box<Expression>),

    /// &expr — adresse de
    AddressOf(Box<Expression>),

    /// *expr — déréférencement
    Dereference(Box<Expression>),

    // ─── Types ───
    /// expr as Type — cast explicite
    Cast { expr: Box<Expression>, target_type: AxleType },

    /// expr is Type — vérification de type runtime
    TypeCheck { expr: Box<Expression>, check_type: AxleType },

    // ─── Contrôle ───
    /// cond ? then : else
    Ternary {
        condition: Box<Expression>,
        then_expr: Box<Expression>,
        else_expr: Box<Expression>,
    },

    /// match (expr) { Pattern => body, ... } — expression match (retourne une valeur)
    Match {
        value: Box<Expression>,
        arms:  Vec<MatchArm>,
    },

    // ─── Lambdas ───
    Lambda {
        params: Vec<Parameter>,
        body:   LambdaBody,
    },

    // ─── Collections ───
    /// 0..10
    Range { start: Box<Expression>, end: Box<Expression> },

    /// { field: value, ... } — initialisation de struct
    StructInit {
        struct_name: Option<String>,
        fields:      Vec<FieldInit>,
    },

    /// [a, b, c]
    ArrayInit(Vec<Expression>),

    /// (a, b, c) — tuple
    TupleInit(Vec<Expression>),

    // ─── Erreur ───
    Error,
}

#[derive(Debug, Clone)]
pub enum StringPart {
    Literal(String),
    Expression(Expression),
}

#[derive(Debug, Clone)]
pub struct FieldInit {
    pub name:  String,
    pub value: Expression,
    pub span:  Span,
}

#[derive(Debug, Clone)]
pub enum LambdaBody {
    Expression(Box<Expression>),
    Block(Block),
}

#[derive(Debug, Clone, PartialEq)]
pub enum BinaryOp {
    // Arithmétique
    Add, Sub, Mul, Div, Mod,
    // Comparaison
    Eq, Ne, Lt, Gt, Lte, Gte,
    // Logique
    And, Or,
    // Bit-à-bit
    BitAnd, BitOr, BitXor, Shl, Shr,
    // Range
    Range,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UnaryOp {
    Neg,        // -x
    Not,        // !x
    BitNot,     // ~x
    Deref,      // *x
    AddressOf,  // &x
}
```

---

## 7. Patterns (match)

```axle
// Syntaxe :
match (result) {
    case Ok  r => print(r.value);
    case Err e => print(e.message);
}

match (priority) {
    case Priority.Critical => handleCritical();
    case Priority.High     => handleHigh();
    case _                 => handleDefault();
}
```

```rust
#[derive(Debug, Clone)]
pub enum Pattern {
    /// case VariantName bindingName — enum variant avec binding
    EnumVariant {
        variant:  String,
        bindings: Vec<String>,
        span:     Span,
    },

    /// case EnumType.Variant — variant qualifié
    QualifiedVariant {
        enum_name: String,
        variant:   String,
        span:      Span,
    },

    /// case _ — wildcard
    Wildcard(Span),

    /// case 42, case "hello" — littéral
    Literal(Expression),

    /// case x — binding variable
    Binding { name: String, span: Span },
}
```

---

## 8. Ownership System in AST (NEW)

### Overview

The ownership system is a **compile-time construct** that flows through three phases:

```
Parser → AST (Parameter.ownership = Borrowed by default)
      ↓
Semantic Analyzer → infers ownership and resolves types
                 → inserts ArenaAllocate, RefcountIncrement/Decrement
      ↓
Codegen → generates allocation strategies (arena/malloc/stack)
```

### Parameter Ownership

Every `Parameter` has an `OwnershipKind`:

```axle
fn process(user: User)           → Borrowed (default)
fn modify(user: mut<User>)       → Mutable
fn consume(user: own<User>)      → Owned
cache.users.add(user)            → implicit Shared (auto-wrapped)
```

The parser produces `OwnershipKind::Borrowed` by default. The semantic analyzer:
1. Detects `mut<Type>` and `own<Type>` syntax → sets `OwnershipKind`
2. Auto-wraps collection parameters in `shared<>`
3. Produces a **`HirProgram`** whose `HirParameter.ownership` carries
   the resolved `OwnershipKind` per parameter.

### Arena Allocation Flow

**User code (before codegen):**
```axle
let user = new User("Alice")
process(user)
cache.users.add(user)
```

**Semantic analyzer output (HIR):**
```
Expression::New { class_name: "User", args: [...] }
  → marked as "request-scoped, doesn't escape"

Expression::MethodCall { MethodCall to cache.users.add }
  → marked as "object stored in collection"
```

**Codegen transformation:**
1. `new` in arena context → `ArenaAllocate { class_name, args }`
2. When stored in collection → `RefcountIncrement` on the value
3. At scope/request end → implicit arena reset (entire arena freed)

### Shared<T> Refcounting

**Collections auto-wrap in refcount:**

```rust
class Cache {
    users: ArrayList<User>
    // Semantic analyzer converts to:
    // users: ArrayList<shared<User>>
}
```

When `cache.users.add(user)` is called:
1. Parser produces: `MethodCall` with argument `user`
2. Sema sees: `ArrayList<shared<User>>` expects `shared<User>`, but got `User`
3. Sema inserts: `RefcountIncrement(user)` around the value
4. Codegen generates: atomic refcount++ operation

### Future & AsyncFuture

**Different types for different concurrency models:**

```axle
spawn fn() { }           → Future<Unit>     (OS thread)
async fn foo() { }       → AsyncFuture<T>   (state machine)
await asyncFn()          → waits for AsyncFuture
```

Parser produces:
- `Spawn(expr)` → type checked to produce `Future<T>`
- `Await(expr)` → must be inside `async fn`, expr must be `AsyncFuture<T>`
- Never confused (codegen produces different code)

---

## 9. Visitor Pattern

```rust
pub trait AstVisitor {
    fn visit_program(&mut self, prog: &Program)         { walk_program(self, prog) }
    fn visit_declaration(&mut self, decl: &Declaration) { walk_declaration(self, decl) }
    fn visit_function(&mut self, func: &FunctionDecl)   { walk_function(self, func) }
    fn visit_class(&mut self, class: &ClassDecl)        { walk_class(self, class) }
    fn visit_struct(&mut self, s: &StructDecl)          { walk_struct(self, s) }
    fn visit_interface(&mut self, i: &InterfaceDecl)    { walk_interface(self, i) }
    fn visit_statement(&mut self, stmt: &Statement)     { walk_statement(self, stmt) }
    fn visit_expression(&mut self, expr: &Expression)   { walk_expression(self, expr) }
    fn visit_type(&mut self, ty: &AxleType)             { let _ = ty; }
    fn visit_block(&mut self, block: &Block)             { walk_block(self, block) }
}

pub fn walk_program(v: &mut dyn AstVisitor, prog: &Program) {
    for decl in &prog.declarations { v.visit_declaration(decl); }
}

pub fn walk_declaration(v: &mut dyn AstVisitor, decl: &Declaration) {
    match &decl.kind {
        DeclarationKind::Function(f)  => v.visit_function(f),
        DeclarationKind::Class(c)     => v.visit_class(c),
        DeclarationKind::Struct(s)    => v.visit_struct(s),
        DeclarationKind::Interface(i) => v.visit_interface(i),
        DeclarationKind::Variable(var) => {
            v.visit_type(&var.var_type);
            if let Some(init) = &var.initializer { v.visit_expression(init); }
        }
        DeclarationKind::Enum(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Import(_)
        | DeclarationKind::ExportList(_) => {}
    }
}

pub fn walk_function(v: &mut dyn AstVisitor, func: &FunctionDecl) {
    for param in &func.params { v.visit_type(&param.param_type); }
    v.visit_type(&func.return_type);
    v.visit_block(&func.body);
}

pub fn walk_block(v: &mut dyn AstVisitor, block: &Block) {
    for stmt in &block.statements { v.visit_statement(stmt); }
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

pub fn walk_struct(v: &mut dyn AstVisitor, s: &StructDecl) {
    for field in &s.fields   { v.visit_type(&field.field_type); }
    for method in &s.methods { v.visit_function(method); }
}

pub fn walk_interface(v: &mut dyn AstVisitor, iface: &InterfaceDecl) {
    for method in &iface.methods {
        for param in &method.params { v.visit_type(&param.param_type); }
        v.visit_type(&method.return_type);
    }
}

pub fn walk_statement(v: &mut dyn AstVisitor, stmt: &Statement) {
    match &stmt.kind {
        StatementKind::Expression(e)     => v.visit_expression(e),
        StatementKind::Return(Some(e))   => v.visit_expression(e),
        StatementKind::Return(None)
        | StatementKind::Break
        | StatementKind::Continue        => {}
        StatementKind::If { condition, then_block, else_block, else_if } => {
            v.visit_expression(condition);
            v.visit_block(then_block);
            if let Some(b) = else_block { v.visit_block(b); }
            if let Some(s) = else_if    { v.visit_statement(s); }
        }
        StatementKind::ForEach { iterable, body, .. }
        | StatementKind::ForIn { range: iterable, body, .. } => {
            v.visit_expression(iterable);
            v.visit_block(body);
        }
        StatementKind::ForLoop { init, condition, update, body } => {
            if let Some(s) = init      { v.visit_statement(s); }
            if let Some(e) = condition { v.visit_expression(e); }
            if let Some(e) = update    { v.visit_expression(e); }
            v.visit_block(body);
        }
        StatementKind::While   { condition, body } => {
            v.visit_expression(condition); v.visit_block(body);
        }
        StatementKind::DoWhile { body, condition } => {
            v.visit_block(body); v.visit_expression(condition);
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
        StatementKind::Block(b)       => v.visit_block(b),
        StatementKind::Declaration(d) => v.visit_declaration(d),
        StatementKind::Unset(_)       => {}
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
                    MatchBody::Block(b)      => v.visit_block(b),
                }
            }
        }
    }
}

pub fn walk_expression(v: &mut dyn AstVisitor, expr: &Expression) {
    match &expr.kind {
        ExpressionKind::Binary { left, right, .. } => {
            v.visit_expression(left); v.visit_expression(right);
        }
        ExpressionKind::Unary { operand, .. }          => v.visit_expression(operand),
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => v.visit_expression(object),
        ExpressionKind::IndexAccess { object, index }  => {
            v.visit_expression(object); v.visit_expression(index);
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            v.visit_expression(callee);
            for a in args { v.visit_expression(a); }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            v.visit_expression(object);
            for a in args { v.visit_expression(a); }
        }
        ExpressionKind::Spawn(e) | ExpressionKind::Await(e)
        | ExpressionKind::AddressOf(e) | ExpressionKind::Dereference(e)
        | ExpressionKind::PostIncrement(e) | ExpressionKind::PostDecrement(e)
        | ExpressionKind::PreIncrement(e)  | ExpressionKind::PreDecrement(e) => {
            v.visit_expression(e);
        }
        ExpressionKind::FutureGet { future, timeout_ms } => {
            v.visit_expression(future);
            if let Some(t) = timeout_ms { v.visit_expression(t); }
        }
        ExpressionKind::Malloc { count, .. }                           => v.visit_expression(count),
        ExpressionKind::New { args, .. }                               => { for a in args { v.visit_expression(a); } }
        ExpressionKind::ArenaAllocate { args, .. }                     => { for a in args { v.visit_expression(a); } }
        ExpressionKind::RefcountIncrement(e) | ExpressionKind::RefcountDecrement(e) => v.visit_expression(e),
        ExpressionKind::Assignment { target, value }
        | ExpressionKind::CompoundAssignment { target, value, .. } => {
            v.visit_expression(target); v.visit_expression(value);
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
                LambdaBody::Block(b)      => v.visit_block(b),
            }
        }
        ExpressionKind::Range { start, end } => {
            v.visit_expression(start); v.visit_expression(end);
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
                    MatchBody::Block(b)      => v.visit_block(b),
                }
            }
        }
        ExpressionKind::IntLiteral(_) | ExpressionKind::FloatLiteral(_)
        | ExpressionKind::StringLiteral(_) | ExpressionKind::CharLiteral(_)
        | ExpressionKind::BoolLiteral(_) | ExpressionKind::NullLiteral
        | ExpressionKind::Identifier(_) | ExpressionKind::This
        | ExpressionKind::Error => {}
    }
}
```

---

## 10. Critères de Validation

### Core AST Structure
- [ ] Tous les nœuds AST compilent sans erreur
- [ ] `AxleType::is_primitive()` retourne `false` pour `StringType`
- [ ] `AxleType::can_be_nullable()` retourne `true` pour `StringType`
- [ ] `Future<T>` (spawn) et `AsyncFuture<T>` (async fn) sont deux variants distincts
- [ ] `ClassMember::Field` utilise `ClassField` avec le champ `is_atomic`, `is_volatile`, etc.
- [ ] `ClassField` n'existe que dans les classes — pas dans les fonctions
- [ ] `ForEach` (of) et `ForIn` (in) sont deux variants distincts dans `StatementKind`
- [ ] `FunctionDecl` inclut `is_inline`
- [ ] `EnumVariant` inclut `Vec<EnumVariantField>` (pas `Vec<AxleType>`)
- [ ] Chaque nœud porte un `Span`
- [ ] Les nœuds récursifs utilisent `Box<>`

### Ownership System (NEW)
- [ ] `Parameter` inclut le champ `ownership: OwnershipKind`
- [ ] `OwnershipKind` a 4 variants: `Borrowed`, `Mutable`, `Owned`, `Shared`
- [ ] `ExpressionKind::New` et `ExpressionKind::ArenaAllocate` sont deux variants distincts
- [ ] `ExpressionKind::RefcountIncrement` et `ExpressionKind::RefcountDecrement` existent
- [ ] Le parser produit `OwnershipKind::Borrowed` par défaut
- [ ] Le semantic analyzer inférera `Mutable` et `Owned` depuis la syntaxe `mut<T>` et `own<T>`
- [ ] Les collections auto-wrappent en `shared<T>` (sema responsibility, pas parser)

### Module Architecture
- [ ] Le crate ne dépend d'aucune crate L2+
- [ ] Le trait `AstVisitor` est implémentable et les `walk_*` descendent correctement

**Prochaine étape** → [03-PARSER.md](03-PARSER.md)

---

*Last Updated : 2026-04-07*
