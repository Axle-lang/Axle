//! Payload structs and small enums carried by `HirExprKind`
//! variants. Each struct names the operator family or shape
//! (`HirArithBinary`, `HirIndexExpr`, `HirMatchArm`, …) and keeps
//! the discriminant enum thin — `HirExprKind::ArithBinary(payload)`
//! boxes only the payload pointer.

use super::call_target::HirLValue;
use super::HirExpr;
use super::{call_target, signedness};
use crate::ids::{ArenaId, TypeId};
use crate::ops::{ArithOp, BitOp, CastKind, CmpOp, LogicOp, UnaryOp};
use crate::program::{HirAllocStrategy, MallocRuntimeCheck};
use crate::ty::HirType;
use axle_diagnostics::Span;

/// Field-initialiser for a struct literal.
#[derive(Debug, Clone)]
pub struct HirFieldInit {
    pub index: u32,
    pub value: HirExpr,
    pub span: Span,
}

/// Payload shared by `HeapAlloc`, `StackAlloc`, `SharedAlloc` — the
/// allocation kind is discriminated by the enclosing `HirExprKind`
/// variant.
#[derive(Debug, Clone)]
pub struct HirAllocation {
    pub ty: TypeId,
    pub args: Vec<HirExpr>,
    /// Routing strategy finalised by
    /// `axle_sema::hir_builder::analysis::alloc_routing`. Codegen
    /// dispatches on the variant; the default
    /// [`HirAllocStrategy::LibcMalloc`] is overridden by sema for
    /// every reachable allocation site.
    pub strategy: HirAllocStrategy,
}

/// Payload for `ArenaAlloc` — like `HirAllocation` plus the arena
/// id the object is pinned to.
#[derive(Debug, Clone)]
pub struct HirArenaAllocation {
    pub ty: TypeId,
    pub args: Vec<HirExpr>,
    pub arena: ArenaId,
    /// Always [`HirAllocStrategy::ArenaBump`]. The field exists so
    /// codegen reads every allocation variant the same way.
    pub strategy: HirAllocStrategy,
}

/// Eager arithmetic binary operator payload.
#[derive(Debug, Clone)]
pub struct HirArithBinary {
    pub op: ArithOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Unified type the two operands must be coerced to before the
    /// operation. Computed by sema (using
    /// `axle_sema::assignability::promote_numeric`) at lowering time;
    /// codegen reads the field instead of re-running the promotion
    /// rule. Defaults to `Unit` when sema couldn't promote — codegen
    /// then falls back to `lhs.ty`.
    pub unified_ty: HirType,
}

/// Comparison binary operator payload.
#[derive(Debug, Clone)]
pub struct HirCmpBinary {
    pub op: CmpOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Common operand type for the comparison. See
    /// [`HirArithBinary::unified_ty`].
    pub unified_ty: HirType,
}

/// Short-circuit logical binary operator payload (`&&` / `||`).
#[derive(Debug, Clone)]
pub struct HirLogicBinary {
    pub op: LogicOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Bit-wise binary operator payload.
#[derive(Debug, Clone)]
pub struct HirBitBinary {
    pub op: BitOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Range expression payload — `lo..hi` or `lo..=hi`.
#[derive(Debug, Clone)]
pub struct HirRangeBinary {
    pub inclusive: bool,
    pub lo: Box<HirExpr>,
    pub hi: Box<HirExpr>,
    /// Signedness witness stamped by sema's
    /// `analysis::range_signedness`. Codegen reads this to pick
    /// `ULE`/`ULT` (both ≥ 0) vs `SLE`/`SLT` (mixed). Default
    /// `MixedSigned` so a HIR constructed before the analysis ran
    /// produces correct (if pessimistic) IR.
    pub signedness: signedness::RangeSignedness,
}

/// Field access payload — `receiver.field` where `index` is the
/// position of the field within the type identified by `origin`.
#[derive(Debug, Clone)]
pub struct HirFieldExpr {
    pub receiver: Box<HirExpr>,
    pub index: u32,
    pub origin: TypeId,
    /// LLVM-attribute summary codegen attaches to the load
    /// instruction that materialises the field's value. Stamped by
    /// sema's `analysis::load_abi_attrs::run` so codegen reads
    /// `load_attrs.nonnull` instead of consulting
    /// `HirType::is_nonnull_pointer` at emit time. `noundef` and
    /// `dereferenceable` slots are reserved for when the load site
    /// carries pointee-size data.
    pub load_attrs: LoadAbiAttrs,
}

/// LLVM attribute summary for a memory load that materialises a
/// pointer-typed value. The fields mirror the LLVM `!nonnull`,
/// `!noundef`, and `!dereferenceable` metadata. Only `nonnull` is
/// currently populated ; the other two need pointee-size data the
/// load site does not always carry today.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoadAbiAttrs {
    pub nonnull: bool,
}

/// Array / pointer index payload — `receiver[idx]`.
#[derive(Debug, Clone)]
pub struct HirIndexExpr {
    pub receiver: Box<HirExpr>,
    pub idx: Box<HirExpr>,
    /// Sema-stamped signedness for the i32→i64 widening codegen
    /// emits before the GEP. Sema's
    /// `analysis::index_signedness` propagates known-nonneg via
    /// the for-of induction set and IntLiteral ≥ 0 leaves.
    pub idx_signedness: signedness::IndexSignedness,
    /// Sema-stamped bounds-guard policy. Default `Checked`; set to
    /// `Elided` by `bounds::check_index_access` when `0 ≤ idx < N`
    /// is provable against the live `BoundsScope` at lowering.
    pub check: signedness::BoundsCheckPolicy,
}

/// `lhs ?? rhs` payload. Lowered by codegen with single evaluation
/// of `lhs` (the result feeds both the null check and the
/// non-null path).
#[derive(Debug, Clone)]
pub struct HirNullCoalesce {
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Payload of a `Ternary` expression — a condition plus two equal-typed
/// branches. An `if` in value position lowers to `Ternary`, so this is
/// the single carrier of every conditional value.
#[derive(Debug, Clone)]
pub struct HirConditional {
    pub cond: Box<HirExpr>,
    pub then_expr: Box<HirExpr>,
    pub else_expr: Box<HirExpr>,
}

/// `match scrutinee { arms… }` payload.
#[derive(Debug, Clone)]
pub struct HirMatch {
    pub scrutinee: Box<HirExpr>,
    pub arms: Vec<HirMatchArm>,
}

/// Call payload. `target` is already resolved by sema; codegen does
/// no additional name lookup.
#[derive(Debug, Clone)]
pub struct HirCallExpr {
    pub target: call_target::HirCallTarget,
    pub args: Vec<HirExpr>,
    /// Span of just the callee identifier (e.g. `print` in
    /// `print("hi")`, `m` in `obj.m(x)`, `Foo` in `new Foo()`). Used
    /// by the LSP semantic-tokens handler so colouring stops at the
    /// identifier rather than spilling onto the parens / args.
    ///
    /// For sema-synthesised calls (refcount inc/dec, ctor / dtor
    /// inserts), this falls back to the enclosing expression span.
    pub callee_span: axle_diagnostics::Span,
    /// Per-call-site facts stamped by sema's `hir_analyses::call_effects`
    /// and read by codegen at the call site (e.g. the LLVM `tail`
    /// qualifier). Defaults pessimistic until the analysis runs.
    pub effect: super::CallEffect,
}

/// Struct literal payload — `StructName { field: value, … }`.
#[derive(Debug, Clone)]
pub struct HirStructInit {
    pub ty: TypeId,
    pub fields: Vec<HirFieldInit>,
    /// Span of just the type identifier (`StructName`). Used by the
    /// LSP semantic-tokens handler to colour only the type name.
    pub name_span: axle_diagnostics::Span,
}

/// Assignment payload — `target = value`.
#[derive(Debug, Clone)]
pub struct HirAssignExpr {
    pub target: HirLValue,
    pub value: Box<HirExpr>,
}

/// Compound assignment payload — `target <op>= value`.
#[derive(Debug, Clone)]
pub struct HirCompoundExpr {
    pub op: CompoundOp,
    pub target: HirLValue,
    pub value: Box<HirExpr>,
}

/// Operator family carried by [`HirCompoundExpr`] — either an
/// arithmetic op (`+=`, `-=`, `*=`, `/=`, `%=`) or a bitwise op
/// (`|=`, `&=`, `^=`, `<<=`, `>>=`). Unifying both under one HIR
/// variant lets codegen reuse the single read-modify-write path
/// (one `lvalue_ptr` evaluation, one load, one store) for both
/// families. A separate `Assign(BitBinary(target_read, rhs))`
/// desugaring would re-evaluate any side effects in the target's
/// index / field path twice; the unified variant evaluates the
/// lvalue once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompoundOp {
    Arith(ArithOp),
    Bit(BitOp),
}

/// Increment / decrement payload — `x++`, `x--`, `++x`, `--x`.
#[derive(Debug, Clone)]
pub struct HirIncDecExpr {
    pub target: HirLValue,
    pub op: IncDecOp,
}

/// Unary operator payload — `-x`, `!x`, `~x`.
#[derive(Debug, Clone)]
pub struct HirUnaryExpr {
    pub op: UnaryOp,
    pub operand: Box<HirExpr>,
}

/// `malloc<T>(count)` — typed array allocation payload.
#[derive(Debug, Clone)]
pub struct HirMallocArray {
    pub elem: HirType,
    pub count: Box<HirExpr>,
    /// Routing strategy finalised by
    /// `axle_sema::hir_builder::analysis::alloc_routing::decide_malloc_array`.
    pub strategy: HirAllocStrategy,
    /// Whether codegen must emit a runtime guard on `count`. Sema
    /// downgrades to [`MallocRuntimeCheck::None`] when `count` is
    /// provably positive.
    pub runtime_check: MallocRuntimeCheck,
}

/// `expr as T` — type cast payload.
#[derive(Debug, Clone)]
pub struct HirCastExpr {
    pub expr: Box<HirExpr>,
    pub to: HirType,
    pub kind: CastKind,
}

/// `expr is T` — runtime type check payload.
///
/// Only the positive form is a node: the parser desugars `expr !is T`
/// to `Unary(LogicalNot, TypeCheck(expr, T))`, so a negation is the
/// logical-not of a positive check, never a distinct shape here.
#[derive(Debug, Clone)]
pub struct HirTypeCheck {
    pub expr: Box<HirExpr>,
    pub against: TypeId,
}

/// `CoroCreate` payload — the async call site after the
/// async-lowering transform. `resume` is the rewritten async fn
/// (the state machine), `frame_type` its synthesised frame class,
/// `args` the original call arguments, evaluated at the site and
/// moved into the frame's parameter fields.
#[derive(Debug, Clone)]
pub struct HirCoroCreate {
    pub resume: crate::ids::FunctionId,
    pub frame_type: crate::ids::TypeId,
    pub args: Vec<HirExpr>,
}

/// `future.timeout(ms)` payload — drive the event loop until the future
/// resolves (consume + yield its value) or the deadline hits, in which
/// case the future is cancelled and `TimeoutException` is thrown.
/// Timeout is the async world's single error channel — caught by the
/// same `try`/`catch` as any other async throw.
#[derive(Debug, Clone)]
pub struct HirAwaitTimeout {
    pub future: Box<HirExpr>,
    pub millis: Box<HirExpr>,
}

/// Which runtime entry the `await` / `join` should call. Stamped by
/// sema at HIR construction; codegen reads the field instead of
/// re-inspecting the future's type (CONV-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AwaitRuntime {
    /// `Future<T>` — drive the coroutine via `axle_coro_await`.
    #[default]
    Coro,
    /// `Task<T>` — join the OS thread via `axle_thread_await`.
    Thread,
}

/// `await future` payload — also minted by `task.join()`.
#[derive(Debug, Clone)]
pub struct HirAwait {
    pub future: Box<HirExpr>,
    /// Which runtime entry to call. Stamped by sema; read by codegen.
    pub runtime: AwaitRuntime,
}

/// One arm of a `match` expression. The `pattern` field uses
/// [`crate::pattern::HirPattern`] — the AST pattern is already
/// lowered to HIR by `axle_sema::hir_builder::expr::match_expr`
/// so codegen never touches `axle_ast::Pattern`.
#[derive(Debug, Clone)]
pub struct HirMatchArm {
    pub pattern: crate::pattern::HirPattern,
    pub guard: Option<HirExpr>,
    pub body: HirExpr,
    pub span: Span,
}

/// Kind of pre/post increment or decrement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncDecOp {
    PreInc,
    PreDec,
    PostInc,
    PostDec,
}
