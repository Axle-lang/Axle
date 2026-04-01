# 02 — AST (nexus_ast)

> **Destinataire** : Agent Claude Code
> **Objectif** : Définir toutes les structures de données de l'AST (Abstract Syntax Tree) du langage Nexus.
> **Prérequis** : Lexer fonctionnel (01-LEXER)
> **Crate** : `crates/nexus_ast/`
> **Dépendances** : Aucune externe (types purs)
> **Estimation** : 3-5 jours

---

## SOMMAIRE

1. [Principes](#1-principes)
2. [Types Nexus (représentation interne)](#2-types-nexus-représentation-interne)
3. [Nœuds AST — Programme](#3-nœuds-ast--programme)
4. [Nœuds AST — Déclarations](#4-nœuds-ast--déclarations)
5. [Nœuds AST — Statements](#5-nœuds-ast--statements)
6. [Nœuds AST — Expressions](#6-nœuds-ast--expressions)
7. [Nœuds AST — Patterns](#7-nœuds-ast--patterns)
8. [Span et position](#8-span-et-position)
9. [Visitor pattern](#9-visitor-pattern)
10. [Critères de validation](#10-critères-de-validation)

---

## 1. Principes

### Règles de conception

1. **Chaque nœud porte un `Span`** — pour les messages d'erreur
2. **Les enums sont exhaustifs** — tout construct du langage a un variant
3. **Pas de mutation** — l'AST est construit par le parser, jamais modifié ensuite
4. **Types séparés** — `NexusType` est sa propre hiérarchie, pas mélangé aux expressions
5. **Box pour la récursion** — les expressions récursives utilisent `Box<Expression>`
6. **IDs uniques** — chaque nœud de déclaration a un `NodeId` unique pour le cross-référencement

### NodeId

```rust
/// Identifiant unique pour chaque nœud de l'AST.
/// Attribué séquentiellement par le parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub u32);

impl NodeId {
    pub fn next(&mut self) -> NodeId {
        let id = *self;
        self.0 += 1;
        id
    }
}
```

---

## 2. Types Nexus (représentation interne)

```rust
/// Représentation d'un type Nexus dans l'AST.
/// À ce stade, les types ne sont PAS encore résolus (pas de type-checking).
#[derive(Debug, Clone, PartialEq)]
pub enum NexusType {
    // === Primitifs ===
    I8, I16, I32, I64,
    U8, U16, U32, U64,
    F32, F64,
    Bool,
    Char,
    StringType,  // "string" (pas String pour éviter conflit Rust)
    Void,

    // === Composés ===
    /// Pointeur : ptr<T>
    Pointer(Box<NexusType>),

    /// Tableau : T[size]  (ex: i32[10])
    Array {
        element_type: Box<NexusType>,
        size: Option<u64>,  // None = taille dynamique
    },

    /// Nullable : T | null
    Nullable(Box<NexusType>),

    /// Tuple : (T1, T2, ...)
    Tuple(Vec<NexusType>),

    /// Type nommé (struct, class, interface, enum, type alias)
    /// Résolu plus tard par nexus_sema
    Named {
        name: String,
        generic_args: Vec<NexusType>,  // ex: ArrayList<i32> → generic_args = [I32]
    },

    /// Future<T> — retour de spawn
    Future(Box<NexusType>),

    /// Type de fonction : fn(T1, T2) : R
    Function {
        params: Vec<NexusType>,
        return_type: Box<NexusType>,
    },

    /// Type inconnu (à inférer) — utilisé quand var sans type explicite
    Inferred,

    /// Type erreur — placeholder quand le parser détecte une erreur de type
    Error,
}
```

---

## 3. Nœuds AST — Programme

```rust
/// Racine de l'AST : un programme est une liste de déclarations top-level.
#[derive(Debug, Clone)]
pub struct Program {
    pub declarations: Vec<Declaration>,
    pub span: Span,
}
```

---

## 4. Nœuds AST — Déclarations

```rust
/// Déclaration top-level ou dans un bloc.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub kind: DeclarationKind,
    pub span: Span,
    pub id: NodeId,
    pub annotations: Vec<Annotation>,
    pub is_export: bool,
}

#[derive(Debug, Clone)]
pub enum DeclarationKind {
    /// function name(params) : ReturnType throws Exception1, Exception2 { body }
    Function(FunctionDecl),

    /// var name: Type = value;
    Variable(VariableDecl),

    /// struct Name { fields }
    Struct(StructDecl),

    /// class Name extends Base implements I1, I2 { members }
    Class(ClassDecl),

    /// interface Name { methods }
    Interface(InterfaceDecl),

    /// enum Name { variants }
    Enum(EnumDecl),

    /// type Alias = ExistingType;
    TypeAlias(TypeAliasDecl),

    /// import { X, Y } from "module";
    Import(ImportDecl),

    /// export { X, Y };
    ExportList(Vec<String>),
}

// --- Détails de chaque déclaration ---

#[derive(Debug, Clone)]
pub struct FunctionDecl {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: NexusType,
    pub body: Block,
    pub throws: Vec<String>,           // Noms des exceptions
    pub is_synchronized: bool,          // synchronized method
    pub generic_params: Vec<GenericParam>,
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    pub param_type: NexusType,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct GenericParam {
    pub name: String,                   // ex: "T"
    pub constraints: Vec<String>,       // ex: ["Comparable", "Serializable"]
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariableDecl {
    pub name: String,
    pub var_type: Option<NexusType>,    // None = inférence
    pub initializer: Option<Expression>,
    pub mutability: Mutability,
    pub is_shared: bool,                // shared var
    pub is_atomic: bool,                // atomic var
    pub is_volatile: bool,              // volatile var
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mutability {
    Var,     // var (mutable par défaut)
    Immut,   // immut (constant)
    Mut,     // mut (explicitement mutable)
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub fields: Vec<StructField>,
    pub generic_params: Vec<GenericParam>,
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub name: String,
    pub field_type: NexusType,
    pub annotations: Vec<Annotation>,
    pub is_shared: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    pub base_class: Option<String>,
    pub interfaces: Vec<String>,
    pub members: Vec<ClassMember>,
    pub generic_params: Vec<GenericParam>,
}

#[derive(Debug, Clone)]
pub enum ClassMember {
    Field(StructField),
    Method(FunctionDecl),
    Constructor(ConstructorDecl),
    Destructor(Block),
}

#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    pub params: Vec<Parameter>,
    pub body: Block,
    pub super_args: Option<Vec<Expression>>,  // super(args)
}

#[derive(Debug, Clone)]
pub struct InterfaceDecl {
    pub name: String,
    pub methods: Vec<InterfaceMethod>,
    pub generic_params: Vec<GenericParam>,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethod {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: NexusType,
    pub throws: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<EnumVariant>,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<NexusType>,  // Pour les enums algébriques : Ok(value), Err(error)
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeAliasDecl {
    pub name: String,
    pub target: NexusType,
}

#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub items: Vec<ImportItem>,
    pub source: String,              // "std/collections", "./module", "./lib.so"
}

#[derive(Debug, Clone)]
pub struct ImportItem {
    pub name: String,
    pub alias: Option<String>,       // import { X as Y }
}

#[derive(Debug, Clone)]
pub struct Annotation {
    pub name: String,                // "GPU", "NodeExport", "Entity", etc.
    pub args: Vec<AnnotationArg>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AnnotationArg {
    /// @GPU(backend="cuda")
    Named { name: String, value: Expression },
    /// @GPU("cuda")
    Positional(Expression),
}
```

---

## 5. Nœuds AST — Statements

```rust
/// Un bloc est une liste de statements entre { }.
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
    /// Déclaration de variable locale
    VariableDecl(VariableDecl),

    /// Expression en tant que statement (ex: foo(), x++, spawn foo())
    Expression(Expression),

    /// return expr;
    Return(Option<Expression>),

    /// if (cond) { then } else { else }
    If {
        condition: Expression,
        then_block: Block,
        else_block: Option<Block>,       // else { ... }
        else_if: Option<Box<Statement>>, // else if { ... }
    },

    /// for (init; cond; update) { body }
    ForLoop {
        init: Option<Box<Statement>>,    // var i = 0
        condition: Option<Expression>,    // i < 10
        update: Option<Expression>,       // i++
        body: Block,
    },

    /// for (var item of collection) { body }
    ForEach {
        variable: String,
        iterable: Expression,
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

    /// switch (expr) { case X: ... default: ... }
    Switch {
        value: Expression,
        cases: Vec<SwitchCase>,
        default: Option<Block>,
    },

    /// match (expr) { Pattern => expr, ... }
    Match {
        value: Expression,
        arms: Vec<MatchArm>,
    },

    /// break;
    Break,

    /// continue;
    Continue,

    /// defer statement;
    Defer(Box<Statement>),

    /// unset variable;
    Unset(String),

    /// free(ptr);
    Free(Expression),

    /// throw ExceptionType { fields };
    Throw(Expression),

    /// try { ... } catch (Type name) { ... } catch ...
    TryCatch {
        try_block: Block,
        catches: Vec<CatchClause>,
    },

    /// try (resource: Type = init, ...) { body }
    TryResources {
        resources: Vec<ResourceDecl>,
        body: Block,
    },

    /// synchronized (lock) { body }
    Synchronized {
        lock: Expression,
        body: Block,
    },

    /// Un bloc de déclaration (class, function locale, etc.)
    Declaration(Declaration),
}

#[derive(Debug, Clone)]
pub struct SwitchCase {
    pub value: Expression,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Expression,  // ou Block
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CatchClause {
    pub exception_type: String,
    pub variable_name: String,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ResourceDecl {
    pub name: String,
    pub resource_type: NexusType,
    pub initializer: Expression,
    pub span: Span,
}
```

---

## 6. Nœuds AST — Expressions

```rust
#[derive(Debug, Clone)]
pub struct Expression {
    pub kind: ExpressionKind,
    pub span: Span,
    /// Type résolu — rempli par nexus_sema, None avant.
    pub resolved_type: Option<NexusType>,
}

#[derive(Debug, Clone)]
pub enum ExpressionKind {
    // === Littéraux ===
    IntLiteral(i64),
    FloatLiteral(f64),
    StringLiteral(String),
    CharLiteral(char),
    BoolLiteral(bool),
    NullLiteral,

    /// String interpolation : "Hello ${name}!"
    /// Décomposé en concaténation par le parser
    StringInterpolation(Vec<StringPart>),

    // === Identifiants ===
    Identifier(String),

    /// this
    This,

    // === Opérateurs binaires ===
    Binary {
        left: Box<Expression>,
        op: BinaryOp,
        right: Box<Expression>,
    },

    // === Opérateurs unaires ===
    Unary {
        op: UnaryOp,
        operand: Box<Expression>,
    },

    // === Accès ===
    /// expr.field
    FieldAccess {
        object: Box<Expression>,
        field: String,
    },

    /// expr?.field (safe navigation)
    SafeFieldAccess {
        object: Box<Expression>,
        field: String,
    },

    /// expr[index]
    IndexAccess {
        object: Box<Expression>,
        index: Box<Expression>,
    },

    // === Appels ===
    /// func(args)
    FunctionCall {
        callee: Box<Expression>,
        args: Vec<Expression>,
        generic_args: Vec<NexusType>,  // func<i32>(args)
    },

    /// object.method(args)
    MethodCall {
        object: Box<Expression>,
        method: String,
        args: Vec<Expression>,
        generic_args: Vec<NexusType>,
    },

    // === Allocation ===
    /// malloc<T>(count)
    Malloc {
        target_type: NexusType,
        count: Box<Expression>,
    },

    /// new ClassName(args)
    New {
        class_name: String,
        args: Vec<Expression>,
        generic_args: Vec<NexusType>,
    },

    // === Concurrence ===
    /// spawn expression
    Spawn(Box<Expression>),

    // === Struct/class initialisation ===
    /// StructName { field1: val1, field2: val2 }
    StructInit {
        name: String,
        fields: Vec<FieldInit>,
    },

    /// [expr1, expr2, ...]
    ArrayInit(Vec<Expression>),

    /// (expr1, expr2) — tuple
    TupleInit(Vec<Expression>),

    // === Pointeurs ===
    /// &expr (adresse de)
    AddressOf(Box<Expression>),

    /// *expr (déréférence)
    Dereference(Box<Expression>),

    // === Type operations ===
    /// expr as Type
    Cast {
        expr: Box<Expression>,
        target_type: NexusType,
    },

    /// expr is Type
    TypeCheck {
        expr: Box<Expression>,
        check_type: NexusType,
    },

    /// expr !is Type  (ou expr !is null)
    TypeCheckNot {
        expr: Box<Expression>,
        check_type: NexusType,
    },

    // === Ternaire ===
    /// cond ? then : else
    Ternary {
        condition: Box<Expression>,
        then_expr: Box<Expression>,
        else_expr: Box<Expression>,
    },

    // === Lambda ===
    /// (params) => expr  ou  (params) => { block }
    Lambda {
        params: Vec<LambdaParam>,
        body: LambdaBody,
    },

    // === Assignation (aussi une expression) ===
    /// variable = expr
    Assignment {
        target: Box<Expression>,
        value: Box<Expression>,
    },

    /// variable += expr (et autres compound)
    CompoundAssignment {
        target: Box<Expression>,
        op: BinaryOp,
        value: Box<Expression>,
    },

    // === Post/Pre incrémentation ===
    /// expr++
    PostIncrement(Box<Expression>),
    /// expr--
    PostDecrement(Box<Expression>),
    /// ++expr
    PreIncrement(Box<Expression>),
    /// --expr
    PreDecrement(Box<Expression>),

    // === Future operations ===
    /// future.await() ou future.await(timeout: 2000)
    Await {
        future: Box<Expression>,
        timeout: Option<Box<Expression>>,
    },

    /// Erreur de parsing — placeholder
    Error,
}

// --- Types auxiliaires ---

#[derive(Debug, Clone)]
pub enum BinaryOp {
    // Arithmétique
    Add, Sub, Mul, Div, Mod,
    // Comparaison
    Eq, NotEq, Less, LessEq, Greater, GreaterEq,
    // Logique
    And, Or,
    // Bit
    BitAnd, BitOr, BitXor, ShiftLeft, ShiftRight,
}

#[derive(Debug, Clone)]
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
    pub param_type: Option<NexusType>,  // Souvent inféré
}

#[derive(Debug, Clone)]
pub enum LambdaBody {
    Expression(Box<Expression>),
    Block(Block),
}
```

---

## 7. Nœuds AST — Patterns

Pour `match` expressions :

```rust
#[derive(Debug, Clone)]
pub enum Pattern {
    /// Ok(value) ou Err(error)
    Variant {
        name: String,
        bindings: Vec<String>,
    },

    /// Littéral : 42, "hello", true
    Literal(Expression),

    /// Variable binding : x (matche tout, bind à x)
    Binding(String),

    /// Wildcard : _ (matche tout, ne bind pas)
    Wildcard,
}
```

---

## 8. Span et Position

```rust
/// Position byte dans le fichier source.
/// Utilisé pour les messages d'erreur et le mapping source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(start: u32, end: u32) -> Self {
        Self { start, end }
    }

    pub fn merge(self, other: Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    pub fn dummy() -> Span {
        Span { start: 0, end: 0 }
    }
}
```

---

## 9. Visitor Pattern

Pour traverser l'AST sans le modifier :

```rust
/// Trait Visitor pour traverser l'AST.
/// Implémenté par chaque passe du compilateur (type-checker, safety analysis, codegen).
pub trait AstVisitor {
    fn visit_program(&mut self, program: &Program);
    fn visit_declaration(&mut self, decl: &Declaration);
    fn visit_function(&mut self, func: &FunctionDecl);
    fn visit_class(&mut self, class: &ClassDecl);
    fn visit_struct(&mut self, strct: &StructDecl);
    fn visit_interface(&mut self, iface: &InterfaceDecl);
    fn visit_statement(&mut self, stmt: &Statement);
    fn visit_expression(&mut self, expr: &Expression);
    fn visit_type(&mut self, ty: &NexusType);
    fn visit_block(&mut self, block: &Block);
}

/// Implémentation par défaut qui traverse récursivement.
/// Les implémentations concrètes override seulement les méthodes qui les intéressent.
pub fn walk_program(visitor: &mut dyn AstVisitor, program: &Program) {
    for decl in &program.declarations {
        visitor.visit_declaration(decl);
    }
}

pub fn walk_declaration(visitor: &mut dyn AstVisitor, decl: &Declaration) {
    match &decl.kind {
        DeclarationKind::Function(f) => visitor.visit_function(f),
        DeclarationKind::Class(c) => visitor.visit_class(c),
        DeclarationKind::Struct(s) => visitor.visit_struct(s),
        DeclarationKind::Interface(i) => visitor.visit_interface(i),
        DeclarationKind::Variable(v) => {
            if let Some(init) = &v.initializer {
                visitor.visit_expression(init);
            }
        }
        _ => {}
    }
}

pub fn walk_block(visitor: &mut dyn AstVisitor, block: &Block) {
    for stmt in &block.statements {
        visitor.visit_statement(stmt);
    }
}

// ... walk_statement, walk_expression, etc.
// Chaque walk_* descend récursivement dans les enfants.
```

---

## 10. Critères de Validation

### Cette phase est terminée quand :

- [ ] Tous les nœuds AST sont définis et compilent
- [ ] Le trait `AstVisitor` est implémentable
- [ ] `NexusType` couvre tous les types du langage
- [ ] Chaque nœud porte un `Span`
- [ ] Les nœuds récursifs utilisent `Box<>`
- [ ] Les tests vérifient la construction manuelle de quelques AST
- [ ] Le crate n'a aucune dépendance externe

### Prochaine étape → `03-PARSER.md`
