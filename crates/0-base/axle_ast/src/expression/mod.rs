//! Expression AST nodes.
//!
//! [`Expression`] carries a span, a node id, and an optional resolved type
//! (filled by `axle_sema`). [`ExpressionKind`] enumerates every expression
//! shape the parser can produce — plus a few compiler-inserted variants
//! (`ArenaAllocate`, `RefcountIncrement`, `RefcountDecrement`) produced
//! by ownership/escape analysis.

mod lambda;
mod number;
mod operators;
mod parts;
mod primitive;
#[cfg(test)]
mod tests;

pub use lambda::{LambdaBody, LambdaParam};
pub use operators::{BinaryOp, UnaryOp, MEMBER_BINDING_POWER, PREFIX_BINDING_POWER};
pub use parts::{FieldInit, StringPart};
pub use primitive::PrimitiveTypeName;

use axle_common::{DataInit, NodeId};
use axle_diagnostics::Span;

use crate::declaration::TypePattern;
use crate::statement::{Block, MatchArm};
use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct Expression {
    pub kind: ExpressionKind,
    pub span: Span,
    /// Stable unique identifier assigned by the parser.
    pub id: NodeId,
    /// `true` when the source wrapped this expression in parentheses
    /// (`( expr )`). Purely cosmetic — it carries no semantic meaning, so
    /// sema and codegen read [`Expression::kind`] and ignore it. Only the
    /// formatter consults it, to preserve the author's grouping instead of
    /// stripping redundant parentheses.
    ///
    /// Set by the parser's grouping rule; defaults to `false`.
    pub parenthesized: bool,
}

impl Expression {
    /// `true` for a path to an existing binding — `it`, `self`, `self.items` —
    /// which can be written again at each use without evaluating anything twice.
    pub fn is_place_path(&self) -> bool {
        match &self.kind {
            ExpressionKind::Identifier(_) | ExpressionKind::SelfExpr => true,
            ExpressionKind::FieldAccess { object, .. } => object.is_place_path(),
            // Every other kind is deliberately outside: it yields a value rather
            // than naming a binding, so writing it again would evaluate an
            // operand twice — a call, a literal, an `IndexAccess`'s index, a
            // `SafeFieldAccess`'s null guard.
            _ => false,
        }
    }

    pub fn new(kind: ExpressionKind, span: Span, id: NodeId) -> Self {
        Self {
            kind,
            span,
            id,
            parenthesized: false,
        }
    }

    /// Mark this expression as parenthesised in the source and return it.
    /// Used by the parser's `( expr )` grouping rule so the formatter can
    /// preserve the author's parentheses. See [`Expression::parenthesized`].
    pub fn into_parenthesized(mut self) -> Self {
        self.parenthesized = true;
        self
    }
}

#[derive(Debug, Clone)]
pub enum ExpressionKind {
    // === Literals ===
    IntLiteral(i128),
    FloatLiteral(f64),
    StringLiteral(String),
    CharLiteral(char),
    BoolLiteral(bool),
    NullLiteral,

    /// String interpolation: "Hello ${name}!"
    /// Decomposed into concatenation by parser
    StringInterpolation(Vec<StringPart>),

    // === Identifiers ===
    Identifier(String),

    /// `self` — the method/constructor receiver.
    SelfExpr,

    /// A primitive type heading a member path: the `i8` of `i8.from(x)` or
    /// `i8.MAX`. Never a value on its own; sema reads the member after it.
    PrimitiveType(PrimitiveTypeName),

    // === Binary operators ===
    Binary {
        left: Box<Expression>,
        op: BinaryOp,
        right: Box<Expression>,
    },

    // === Unary operators ===
    Unary {
        op: UnaryOp,
        operand: Box<Expression>,
    },

    // === Access ===
    /// expr.field
    FieldAccess {
        object: Box<Expression>,
        field: String,
    },

    /// `expr.0`, `expr.1`, … — access the i-th element of a tuple.
    /// Distinct from [`FieldAccess`] because the selector is a
    /// positional index, not a declared field name.
    TupleAccess {
        object: Box<Expression>,
        index: u32,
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

    /// `Namespace::name` — a scoped path (`Color::Red`, `Math::floor`).
    ///
    /// The namespace may carry **type arguments**: `Box<i32>::kindName()`
    /// names a static on one instantiation, and only an instantiation has
    /// bodies to call. They sit here rather than on the call, because they
    /// belong to the namespace and not to the method: a path is a name, and
    /// `Box<i32>` is the name being given.
    ScopedPath {
        namespace: Box<Expression>,
        name: String,
        generic_args: Vec<AxleType>,
    },

    // === Calls ===
    /// `name: value` in an argument list — `Texture::checker(size: 128, …)`.
    ///
    /// A wrapper the parser puts around a written argument, never a value in
    /// its own right: the name is checked against the parameter it sits in
    /// front of and then dropped, so the HIR sees only `value`. It exists
    /// because the name has to survive from the parser to the point where the
    /// callee's signature is known, and that point is in sema.
    ///
    /// Reaching [`crate::expression::ExpressionKind`]'s ordinary lowering means it was
    /// written somewhere no signature could check it; that is a diagnostic,
    /// not a silent unwrap, so a name is never quietly ignored.
    NamedArg {
        name: String,
        /// Span of the name alone, so the diagnostic underlines the label
        /// rather than the whole argument.
        name_span: Span,
        value: Box<Expression>,
    },

    /// func(args)
    FunctionCall {
        callee: Box<Expression>,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    /// object.method(args)
    MethodCall {
        object: Box<Expression>,
        method: String,
        /// Span of just the method identifier (`method` in
        /// `object.method(args)`). Used by LSP semantic-tokens.
        method_span: Span,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    /// `object?.method(args)` — null-guarded method call. When `object`
    /// is `null` the call is skipped and the whole expression is `null`;
    /// otherwise it behaves like `MethodCall`. The result type is the
    /// method's return type made nullable (`R | null`).
    SafeMethodCall {
        object: Box<Expression>,
        method: String,
        method_span: Span,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    // === Allocation ===
    /// `share x` / `share new C(…)` — an owned value, or a fresh allocation, in a counted block.
    Share(Box<Expression>),
    /// `unshare s` — sole ownership back (`T | null`); consumes `s` either way.
    Unshare(Box<Expression>),
    /// `downgrade s` — a `Weak<T>` onto the block `s` names; `s` stays live.
    Downgrade(Box<Expression>),
    /// `upgrade w` — a `Shared<T>` while the object lives, else `null`.
    Upgrade(Box<Expression>),
    /// `copy a` — an independent duplicate of a struct value; `a` stays live.
    Copy(Box<Expression>),
    /// `own a` — the struct value itself, handed to a new owner; `a` is dead.
    Own(Box<Expression>),
    /// `mut a` in an argument position — the caller grants the callee the right to write `a`.
    Mutable(Box<Expression>),

    /// `new T[count]` — a heap buffer of `count` slots, zeroed unless the form
    /// is `new unzeroed T[count]` (see [`DataInit`]). `element_type` is spelled,
    /// never inferred, so the size of what is allocated is on the line that
    /// allocates it.
    NewArray {
        element_type: AxleType,
        count: Box<Expression>,
        data_init: DataInit,
    },

    /// `sizeof<T>()` — the byte size of a type, as a compile-time constant.
    SizeOf(AxleType),

    /// `offsetof(T, field)` — the byte offset of `field` within `T`.
    ///
    /// The field is a **name**, not an expression: there is no value to
    /// evaluate, and a record's field is not in scope as a binding. Sema
    /// resolves it against `T`'s declared layout.
    OffsetOf {
        target_type: AxleType,
        field: String,
    },

    /// `new ClassName(args)`; `share new ClassName(args)` wraps it in [`Share`](Self::Share).
    New {
        class_name: String,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    // === Ownership & Memory ===
    /// Compiler-inserted: arena-allocated object (replaces New when escape analysis confirms local)
    ArenaAllocate {
        class_name: String,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    /// Compiler-inserted: increment reference count when shared<T> stored in collection
    RefcountIncrement {
        object: Box<Expression>,
    },

    /// Compiler-inserted: decrement reference count when shared<T> removed from collection
    RefcountDecrement {
        object: Box<Expression>,
    },

    // === Concurrency ===
    /// spawn expression
    Spawn(Box<Expression>),

    /// async { block } — creates a Future without explicit function.
    /// Parsed by `expressions::prefix::parse_async_block_expr`; sema refuses
    /// it at expression position with E0701 (`hir_checks::unsupported_features`).
    AsyncBlock(Block),

    /// { statements... } — block expression (e.g., match arm body, inline block)
    Block(Block),

    // === Struct/class initialization ===
    /// StructName { field1: val1, field2: val2 }
    StructInit {
        name: String,
        /// Span of just the type identifier (`StructName`). Used by
        /// the LSP semantic-tokens handler to colour only the type
        /// name rather than the whole literal expression.
        name_span: Span,
        fields: Vec<FieldInit>,
        /// `..base` — the value every field the literal does not supply is
        /// read from. Evaluated **once**, before any field is read out of it.
        spread: Option<Box<Expression>>,
    },

    /// [expr1, expr2, ...]
    ArrayInit(Vec<Expression>),

    /// `...expr` — a spread element. Only legal as a direct child of an
    /// array literal's element list (or a `+` / `.concat` operand, which
    /// sema treats as an implicit spread); anywhere else sema rejects it
    /// with E0735. `expr` must be an array `T[]`, whose elements are all
    /// copied into the enclosing literal's fresh runtime-sized buffer.
    Spread(Box<Expression>),

    /// `T[count]` (zero-init) or `T[count](value)` typed-array
    /// constructor. The parser synthesises a default `value` when the
    /// explicit-fill form is omitted, so this variant always carries a
    /// concrete value alongside its `count`. `count` must be a
    /// non-negative integer literal — sema enforces that.
    ArrayRepeat {
        value: Box<Expression>,
        count: Box<Expression>,
    },

    /// (expr1, expr2) — tuple
    TupleInit(Vec<Expression>),

    // === Pointers ===
    /// &expr (address of)
    AddressOf(Box<Expression>),

    /// *expr (dereference)
    Dereference(Box<Expression>),

    // === Type operations ===
    /// expr as Type
    Cast {
        expr: Box<Expression>,
        target_type: AxleType,
    },

    /// expr is Type. `!is` is parsed as `Unary(LogicalNot, TypeCheck(..))`
    /// rather than a dedicated variant, so a single `TypeCheck` shape
    /// covers both the positive and negated forms.
    TypeCheck {
        expr: Box<Expression>,
        check_type: AxleType,
    },

    // === Ternary ===
    /// cond ? then : else
    Ternary {
        condition: Box<Expression>,
        then_expr: Box<Expression>,
        else_expr: Box<Expression>,
    },

    // === Inline catch ===
    /// `expr catch e { handler }` (or `catch _ { … }`) — handle a single
    /// fallible expression in value position: yield `body`'s value on
    /// success, else bind the exception and run `handler` (which supplies
    /// a value or exits). `binding` is `None` for `catch _`.
    ///
    /// Sema desugars it to a block wrapping a `try/catch`.
    CatchExpr {
        body: Box<Expression>,
        binding: Option<String>,
        handler: Block,
    },

    // === Lambda ===
    /// (params) => expr or (params) => { block }
    /// Optional async keyword: async (params) => expr
    Lambda {
        params: Vec<LambdaParam>,
        body: LambdaBody,
        is_async: bool,
    },

    // === Assignment ===
    /// variable = expr
    Assignment {
        target: Box<Expression>,
        value: Box<Expression>,
    },

    /// variable += expr (and other compound)
    CompoundAssignment {
        target: Box<Expression>,
        op: BinaryOp,
        value: Box<Expression>,
    },

    // === Post/Pre increment ===
    /// expr++
    PostIncrement(Box<Expression>),
    /// expr--
    PostDecrement(Box<Expression>),
    /// ++expr
    PreIncrement(Box<Expression>),
    /// --expr
    PreDecrement(Box<Expression>),

    // === Future operations ===
    /// `await future` — block until the future resolves.
    Await(Box<Expression>),
    /// `await all futures` — join every future in `futures : Future<T>[]`,
    /// resolving to `T[]` once all have settled. Sugar for
    /// `await Async::all(futures)`; `all` is a contextual keyword
    /// recognised only right after `await`.
    AwaitAll(Box<Expression>),

    // === Match expression ===
    /// match value { arm1, arm2, ... }
    /// In Axle, match is an expression (returns a value) like Rust.
    /// StatementKind::Match exists for parser compatibility but semantically
    /// wraps this ExpressionKind::Match inside StatementKind::Expression.
    Match {
        value: Box<Expression>,
        arms: Vec<MatchArm>,
    },

    /// `match type T { Pattern => body, … }` — a compile-time type
    /// switch (distinct from the value `Match` above). Resolved by sema:
    /// folded to the chosen arm when the scrutinee is concrete, or carried
    /// to instantiation in a generic body.
    MatchType {
        scrutinee: Box<AxleType>,
        arms: Vec<MatchTypeArm>,
    },

    /// Parsing error — placeholder
    Error,
}

/// One arm of a [`ExpressionKind::MatchType`].
#[derive(Debug, Clone)]
pub struct MatchTypeArm {
    pub pattern: TypePattern,
    pub body: MatchTypeBody,
    pub span: Span,
}

/// Right side of a `match type` arm.
#[derive(Debug, Clone)]
pub enum MatchTypeBody {
    /// A value expression (`i32 => intToString(x)`).
    Expr(Box<Expression>),
    /// `_ => unsupported "msg"` — selecting it is a compile-time error.
    Unsupported(String),
}
