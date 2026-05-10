//! `HirStmt` / `HirBlock` — statement-level HIR.
//!
//! Mirrors the AST's `StatementKind` variants but with fields
//! re-typed for the HIR (locals by `LocalId`, types by `HirType`,
//! children as `HirExpr` / `HirStmt`). Decoration like `span` stays
//! on every node for diagnostics.

use crate::expr::HirExpr;
use crate::ids::LocalId;
use crate::ty::HirType;
use axle_ast::Mutability;
use axle_diagnostics::Span;

/// A sequence of statements — the body of a function, block
/// expression, `if`-branch, loop body, etc.
///
/// `stmts` captures side-effects only; the optional tail expression
/// in `result` carries the block's return value when it's used in
/// expression position (e.g. `let x = { compute(); answer };`). A
/// plain block without trailing expression has `result: None` and
/// is typed `HirType::Unit` by the containing expression / function.
#[derive(Debug, Clone)]
pub struct HirBlock {
    pub stmts: Vec<HirStmt>,
    /// Trailing expression: its value is the block's value.
    /// `None` for statement-position blocks.
    pub result: Option<Box<HirExpr>>,
    pub span: Span,
}

impl HirBlock {
    pub fn empty(span: Span) -> Self {
        Self {
            stmts: Vec::new(),
            result: None,
            span,
        }
    }

    pub fn new(stmts: Vec<HirStmt>, span: Span) -> Self {
        Self {
            stmts,
            result: None,
            span,
        }
    }

    /// Construct a block with a trailing expression.
    pub fn with_result(stmts: Vec<HirStmt>, result: HirExpr, span: Span) -> Self {
        Self {
            stmts,
            result: Some(Box::new(result)),
            span,
        }
    }
}

/// A typed statement — carries a span plus its variant-specific data.
#[derive(Debug, Clone)]
pub struct HirStmt {
    pub span: Span,
    pub kind: HirStmtKind,
}

impl HirStmt {
    pub fn new(kind: HirStmtKind, span: Span) -> Self {
        Self { span, kind }
    }
}

/// Every statement shape the AST can produce. Mirror of
/// `axle_ast::StatementKind` with fields re-typed for HIR.
///
/// NOTE: Nested `Declaration` statements (functions/classes/… inside
/// a block) are represented via the `NestedItem` carrier; the full
/// declaration types live on `HirProgram`.
#[derive(Debug, Clone)]
pub enum HirStmtKind {
    /// `let x : T = init;`  /  `const x : T = init;`.
    VariableDecl(HirVariableDecl),

    /// Expression emitted for its side effects (`call();`, `x + 1;`).
    Expression(HirExpr),

    /// `return;` / `return expr;`.
    Return(Option<HirExpr>),

    /// `if cond { then } else { else_branch }` / chained else-if.
    If(HirIfStmt),

    /// `while cond { body }`.
    While(HirWhileStmt),

    /// `do { body } while cond`.
    DoWhile(HirDoWhileStmt),

    /// Classic C-style `for (init; cond; update) { body }`.
    ForLoop(HirForLoopStmt),

    /// `for x of iterable { body }` — value iteration.
    ForOf(HirForOfStmt),

    /// `for i in iterable { body }` — index/key iteration.
    ForIn(HirForInStmt),

    /// `switch value { cases; default }`.
    Switch(HirSwitchStmt),

    /// `break;`.
    Break,

    /// `continue;`.
    Continue,

    /// `throw expr;`.
    Throw(HirExpr),

    /// `try { try_block } catch(T e) { body } …`.
    TryCatch(HirTryCatchStmt),

    /// `try(resources) { body }` — try-with-resources.
    TryResources(HirTryResourcesStmt),

    /// `synchronized (lock) { body }` — `lock` is optional.
    Synchronized(HirSynchronizedStmt),

    /// `defer stmt;` — run `stmt` at scope exit (LIFO).
    Defer(Box<HirStmt>),

    /// `free(expr);`.
    Free(HirExpr),

    /// `super(args);` — inside a derived-class constructor.
    SuperCall(HirSuperCall),

    /// `unset(name);` — remove a variable from scope.
    Unset(LocalId),

    /// `{ nested block }`.
    Block(HirBlock),

    /// `for i of lo..hi { dst[i] = byte_const; }` — recognised by
    /// sema's `transforms::array_idioms` pass and codegen-lowered to
    /// a single `@llvm.memset` call. The `value` is HIR-known to be
    /// byte-replicable for `elem_ty`. Audit
    /// `AXLE_HIR_AUDIT_REPORT.md` §3.5.
    ArrayFill(HirArrayFillStmt),

    /// `for i of lo..hi { dst[i] = src[i]; }` — recognised by sema's
    /// `transforms::array_idioms` pass and codegen-lowered to a
    /// single `@llvm.memcpy` call. `dst` and `src` are pointer-like
    /// receivers of the same `elem_ty`. Audit
    /// `AXLE_HIR_AUDIT_REPORT.md` §3.5.
    ArrayCopy(HirArrayCopyStmt),

    /// A nested declaration (`fn`, `class`, `struct`, …) appearing
    /// inside a function body. Stored by its HirProgram index so the
    /// statement list stays shallow.
    ///
    /// **Closure-capture is unsupported**: a nested `fn` lowered to
    /// a top-level [`crate::HirFunction`] cannot reach the enclosing
    /// function's locals. Sema emits E0002 (`undefined_variable`)
    /// when the body refers to an outer binding. The
    /// [`NestedItemRef::Type`] variant is rejected by codegen with
    /// `Unsupported(UNSUPPORTED_NESTED_TYPE)` — only nested
    /// functions reach a real lowering.
    NestedItem(NestedItemRef),

    /// Sema emitted a diagnostic on this statement but kept the block
    /// walkable for further error collection. Codegen must not see this
    /// in a valid compilation — encountering it is an ICE analogous to
    /// `HirExprKind::Error`.
    Error,
}

/// Variable declaration payload — `let` / `const`.
#[derive(Debug, Clone)]
pub struct HirVariableDecl {
    pub local: LocalId,
    pub name: String,
    pub ty: HirType,
    pub init: Option<HirExpr>,
    pub mutability: Mutability,
}

/// `if` statement payload with optional `else` / `else if` branches.
#[derive(Debug, Clone)]
pub struct HirIfStmt {
    pub condition: HirExpr,
    pub then_block: HirBlock,
    pub else_block: Option<HirBlock>,
    pub else_if: Option<Box<HirStmt>>,
}

/// `while cond { body }` payload.
#[derive(Debug, Clone)]
pub struct HirWhileStmt {
    pub condition: HirExpr,
    pub body: HirBlock,
    /// `@vectorize` hint copied verbatim from the AST. Codegen
    /// attaches an `!llvm.loop` metadata node carrying the matching
    /// `llvm.loop.vectorize.enable` property when this is `Some`.
    pub vectorize_hint: Option<axle_common::VectorizeHint>,
}

/// `do { body } while cond` payload.
#[derive(Debug, Clone)]
pub struct HirDoWhileStmt {
    pub body: HirBlock,
    pub condition: HirExpr,
    pub vectorize_hint: Option<axle_common::VectorizeHint>,
}

/// C-style `for (init; cond; update) { body }` payload.
#[derive(Debug, Clone)]
pub struct HirForLoopStmt {
    pub init: Option<Box<HirStmt>>,
    pub condition: Option<HirExpr>,
    pub update: Option<HirExpr>,
    pub body: HirBlock,
    pub vectorize_hint: Option<axle_common::VectorizeHint>,
}

/// `for x of iterable { body }` payload.
#[derive(Debug, Clone)]
pub struct HirForOfStmt {
    pub pattern: HirForPattern,
    pub iterable: HirExpr,
    pub body: HirBlock,
    pub vectorize_hint: Option<axle_common::VectorizeHint>,
    /// `true` when `body` reaches an outer-`continue` (i.e. one
    /// targeting THIS loop, not a nested inner loop). Codegen reads
    /// the flag to pick between two emission shapes:
    ///
    /// - `true` → dedicated `update_bb` so the `continue` has a
    ///   stable branch target before the increment.
    /// - `false` → fold the increment into the body's tail, saving
    ///   a basic block + a latch branch.
    ///
    /// Computed by [`axle_sema::hir_builder::analysis::loop_shape::run`].
    /// Defaults to `false`; the field stays meaningful only after
    /// the analysis ran.
    pub has_outer_continue: bool,
}

/// `for i in iterable { body }` payload.
#[derive(Debug, Clone)]
pub struct HirForInStmt {
    pub pattern: HirForPattern,
    pub iterable: HirExpr,
    pub body: HirBlock,
    pub vectorize_hint: Option<axle_common::VectorizeHint>,
    /// See [`HirForOfStmt::has_outer_continue`]. Same semantics.
    pub has_outer_continue: bool,
}

/// `switch value { cases; default }` payload.
#[derive(Debug, Clone)]
pub struct HirSwitchStmt {
    pub value: HirExpr,
    pub cases: Vec<HirSwitchCase>,
    pub default: Option<HirBlock>,
}

/// `try { try_block } catch(T e) { body } …` payload.
#[derive(Debug, Clone)]
pub struct HirTryCatchStmt {
    pub try_block: HirBlock,
    pub catches: Vec<HirCatchClause>,
}

/// `try(resources) { body }` payload — try-with-resources.
#[derive(Debug, Clone)]
pub struct HirTryResourcesStmt {
    pub resources: Vec<HirResourceDecl>,
    pub body: HirBlock,
}

/// `synchronized (lock) { body }` payload.
#[derive(Debug, Clone)]
pub struct HirSynchronizedStmt {
    pub lock: Option<HirExpr>,
    pub body: HirBlock,
}

/// `super(args);` payload — inside a derived-class constructor.
///
/// Sema resolves `base_class` + `base_ctor` once at lowering time
/// so codegen reads them directly instead of re-walking
/// `class_bases` / `constructors` indices on every site. Both stay
/// `Option` so a diagnostic-only path (e.g. `super(...)` outside a
/// class — already E0001'd) can produce well-formed HIR with
/// `None` placeholders.
#[derive(Debug, Clone)]
pub struct HirSuperCall {
    pub args: Vec<HirExpr>,
    /// Resolved base class. `None` when the surrounding context
    /// has no base or sema couldn't resolve it (diag already
    /// raised).
    pub base_class: Option<crate::ids::TypeId>,
    /// Resolved base-class constructor. `None` when `base_class`
    /// is `None` or the base has no `__ctor` registered.
    pub base_ctor: Option<crate::ids::FunctionId>,
}

/// `for i of lo..hi { dst[i] = byte_const; }` payload — a memset
/// idiom. The pass that synthesises this stmt
/// (`axle_sema::hir_builder::transforms::array_idioms`) guarantees:
///   * `dst.ty` is pointer-like and `elem_ty == dst.ty.peel_indexable()`.
///   * `value` is a literal whose storage bytes are all the same
///     (`byte_replicable_value` in the codegen emitter).
///   * `range.lo` / `range.hi` do not reference any local that was
///     introduced inside the original loop body — the bounds are
///     hoistable to the loop preheader.
#[derive(Debug, Clone)]
pub struct HirArrayFillStmt {
    pub dst: HirExpr,
    pub elem_ty: HirType,
    pub range: crate::expr::HirRangeBinary,
    pub value: HirExpr,
}

/// `for i of lo..hi { dst[i] = src[i]; }` payload — a memcpy idiom.
/// Sema's synthesiser guarantees `dst.ty` and `src.ty` are both
/// pointer-like, `elem_ty == dst.ty.peel_indexable()`, and that
/// `dst` / `src` denote distinct buffers wherever statically
/// observable; codegen still rejects same-SSA-pointer cases at
/// emission time as a defensive guard.
#[derive(Debug, Clone)]
pub struct HirArrayCopyStmt {
    pub dst: HirExpr,
    pub src: HirExpr,
    pub elem_ty: HirType,
    pub range: crate::expr::HirRangeBinary,
}

/// Pattern binding the iteration variable in a `for-of` / `for-in`.
#[derive(Debug, Clone)]
pub enum HirForPattern {
    /// Single binding: `for x of items`.
    Identifier(LocalId),
    /// Destructure: `for [a, b] of pairs` — bindings in order.
    Destructure(Vec<LocalId>),
}

/// One `switch` case with its guard values and body block.
#[derive(Debug, Clone)]
pub struct HirSwitchCase {
    pub values: Vec<HirExpr>,
    pub body: HirBlock,
    pub span: Span,
}

/// One `catch(T variable) { body }` clause.
#[derive(Debug, Clone)]
pub struct HirCatchClause {
    pub exception_type: HirType,
    pub variable: LocalId,
    pub variable_name: String,
    pub body: HirBlock,
    pub span: Span,
}

/// One resource binding inside a `try(…) { … }`.
#[derive(Debug, Clone)]
pub struct HirResourceDecl {
    pub local: LocalId,
    pub name: String,
    pub ty: HirType,
    pub init: HirExpr,
    pub span: Span,
}

/// Reference to a declaration that appears nested inside a block.
/// The actual declaration is stored on `HirProgram`; this carrier
/// keeps the statement list homogeneous.
///
/// The specific kind (function / struct / class / …) is resolved
/// via the respective id — only one of the optional ids is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NestedItemRef {
    Function(crate::ids::FunctionId),
    Type(crate::ids::TypeId),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_block_construction() {
        let b = HirBlock::empty(Span::dummy());
        assert!(b.stmts.is_empty());
    }

    #[test]
    fn break_continue_kinds() {
        let brk = HirStmt::new(HirStmtKind::Break, Span::dummy());
        let cont = HirStmt::new(HirStmtKind::Continue, Span::dummy());
        assert!(matches!(brk.kind, HirStmtKind::Break));
        assert!(matches!(cont.kind, HirStmtKind::Continue));
    }

    #[test]
    fn for_pattern_variants() {
        let _ = HirForPattern::Identifier(LocalId::new(0));
        let _ = HirForPattern::Destructure(vec![LocalId::new(1), LocalId::new(2)]);
    }
}
