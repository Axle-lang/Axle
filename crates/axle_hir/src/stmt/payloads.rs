//! Payload structs + small enums carried by `HirStmtKind` variants.
//! Kept together so adding a new statement shape touches one file
//! for the data and one file (mod.rs) for the discriminant.

use super::{HirBlock, HirStmt};
use crate::expr::{HirExpr, HirRangeBinary};
use crate::ids::{LocalId, TypeId};
use crate::ty::HirType;
use axle_ast::Mutability;
use axle_diagnostics::Span;

/// `throw expr;` payload. `thrown_class` is the resolved class id
/// after sema peels pointer/nullable wrappers off `value.ty` — the
/// id codegen passes to `__axle_throw`. `None` for non-class throws
/// (the abort path doesn't need a class id, and the dispatch chain
/// treats it as "doesn't match any catch"). Sema's `stmt::exceptions`
/// is the sole writer.
#[derive(Debug, Clone)]
pub struct HirThrowStmt {
    pub value: HirExpr,
    pub thrown_class: Option<TypeId>,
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
    /// `true` when every arena allocation in the body is provably
    /// confined to one iteration. Codegen wraps the body between
    /// `axle_arena_mark` and `axle_arena_reset_to_mark`, capping
    /// peak arena RSS at one iteration's footprint. Computed by
    /// [`axle_sema::hir_builder::analysis::loop_arena_scope::compute`].
    pub arena_per_iteration: bool,
    /// Final unroll / vectorise directive, decided by
    /// `axle_sema::hir_builder::analysis::loop_unroll`. Codegen
    /// attaches the matching `!llvm.loop` metadata without
    /// inspecting the body.
    pub unroll_directive: super::LoopUnrollDirective,
}

/// `do { body } while cond` payload.
#[derive(Debug, Clone)]
pub struct HirDoWhileStmt {
    pub body: HirBlock,
    pub condition: HirExpr,
    pub vectorize_hint: Option<axle_common::VectorizeHint>,
    /// See [`HirWhileStmt::arena_per_iteration`].
    pub arena_per_iteration: bool,
    /// See [`HirWhileStmt::unroll_directive`].
    pub unroll_directive: super::LoopUnrollDirective,
}

/// C-style `for (init; cond; update) { body }` payload.
#[derive(Debug, Clone)]
pub struct HirForLoopStmt {
    pub init: Option<Box<HirStmt>>,
    pub condition: Option<HirExpr>,
    pub update: Option<HirExpr>,
    pub body: HirBlock,
    pub vectorize_hint: Option<axle_common::VectorizeHint>,
    /// See [`HirWhileStmt::arena_per_iteration`].
    pub arena_per_iteration: bool,
    /// See [`HirWhileStmt::unroll_directive`].
    pub unroll_directive: super::LoopUnrollDirective,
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
    /// See [`HirWhileStmt::arena_per_iteration`].
    pub arena_per_iteration: bool,
    /// See [`HirWhileStmt::unroll_directive`].
    pub unroll_directive: super::LoopUnrollDirective,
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
    /// See [`HirWhileStmt::arena_per_iteration`].
    pub arena_per_iteration: bool,
    /// See [`HirWhileStmt::unroll_directive`].
    pub unroll_directive: super::LoopUnrollDirective,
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
    pub range: HirRangeBinary,
    pub value: HirExpr,
    /// Pre-extracted memset byte. The synthesiser
    /// (`transforms::array_idioms::recognise_fill`) only emits the
    /// stmt when `value` is byte-replicable for `elem_ty`, so this
    /// is always `Some` in well-formed HIR. Codegen reads the field
    /// directly instead of re-running
    /// `axle_hir::array_fill::extract_fill_byte` at lowering time.
    pub fill_byte: u8,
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
    pub range: HirRangeBinary,
    /// Lowering shape sema picked for the copy. `Inline { bytes }`
    /// when sema proved a static byte count below
    /// `axle_common::limits::MEMCPY_INLINE_MAX_BYTES` so codegen
    /// routes through `@llvm.memcpy.inline` ; `RuntimeIntrinsic`
    /// otherwise (dynamic count, large count, or non-primitive
    /// element whose storage size sema can't fold). The decision
    /// used to live in codegen as `if let Some(n) = total_bytes.get_zero_extended_constant() { … }`.
    pub lower_mode: ArrayBulkMode,
}

/// Lowering shape for a bulk memory operation (`ArrayCopy`).
///
/// `Inline { bytes }` routes through `@llvm.memcpy.inline` (LLVM
/// guarantees expansion to a fixed load+store sequence) ;
/// `RuntimeIntrinsic` falls back to `@llvm.memcpy` where LLVM's
/// own heuristics pick the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayBulkMode {
    /// Static byte count `bytes ∈ 1..=MEMCPY_INLINE_MAX_BYTES`.
    Inline { bytes: u32 },
    /// Dynamic count, zero count, or count above the inline cap.
    RuntimeIntrinsic,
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
