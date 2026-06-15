//! `HirExpr` — typed expression nodes produced by sema and consumed
//! by codegen / memory analyses.
//!
//! Every `HirExpr` carries:
//! - `id: HirNodeId` — stable identifier, distinct from AST NodeId.
//! - `span: Span` — source location (may be anonymous for synthesised nodes).
//! - `ty: HirType` — **always present**, never `Option`. Sema
//!   guarantees completeness before handing the HIR downstream.
//! - `kind: HirExprKind` — the variant.
//!
//! Notable design choices:
//!
//! - Literals carry their classified type implicitly via `ty`, but the
//!   variant name still names the primitive kind (`IntLiteral(i64)`,
//!   `FloatLiteral(f64)`, …).
//! - Binary operators are split per family (`ArithBinary`, `CmpBinary`,
//!   `LogicBinary`, `BitBinary`, `RangeBinary`). String concatenation
//!   is a first-class variant (`StringConcat`), not an overloaded
//!   `Add`.
//! - Allocation is split by storage (`StackAlloc`, `ArenaAlloc`,
//!   `HeapAlloc`, `MallocArray`). Codegen dispatches on the variant;
//!   it doesn't re-derive the decision.
//! - A call's target is an enum (`HirCallTarget`) already resolved by
//!   sema — function / method / builtin / constructor / lambda / import.
//!
//! The payload structs (`HirArithBinary`, `HirCallExpr`, …) live in
//! [`payloads`]; the call-site enum and lvalue shape live in
//! [`call_target`]. Both are re-exported here so consumers keep
//! their `use axle_hir::expr::HirArithBinary` etc. imports
//! unchanged.

mod call_effect;
mod call_target;
mod payloads;
mod predicates;
mod signedness;
mod vector_op;

pub use call_effect::{CallEffect, TailPosition};
pub use call_target::{HirCallTarget, HirLValue};
pub use payloads::{
    AwaitRuntime, CompoundOp, HirAllocation, HirArenaAllocation, HirArithBinary, HirAssignExpr,
    HirAwait, HirAwaitTimeout, HirBitBinary, HirCallExpr, HirCastExpr, HirCmpBinary,
    HirCompoundExpr, HirConditional, HirCoroCreate, HirFieldExpr, HirFieldInit, HirIncDecExpr,
    HirIndexExpr, HirLogicBinary, HirMallocArray, HirMatch, HirMatchArm, HirNullCoalesce,
    HirRangeBinary, HirStructInit, HirTypeCheck, HirUnaryExpr, IncDecOp, LoadAbiAttrs,
};
pub use signedness::{BoundsCheckPolicy, IndexSignedness, RangeSignedness};
pub use vector_op::{VectorElem, VectorOp, VectorShape};

use crate::ids::{GlobalId, HirNodeId, LambdaId, LocalId, ParamId, StringId, TypeId};
use crate::ty::HirType;
use axle_diagnostics::Span;

/// A typed expression node.
#[derive(Debug, Clone)]
pub struct HirExpr {
    pub id: HirNodeId,
    pub span: Span,
    pub ty: HirType,
    pub kind: HirExprKind,
}

impl HirExpr {
    pub fn new(id: HirNodeId, span: Span, ty: HirType, kind: HirExprKind) -> Self {
        Self { id, span, ty, kind }
    }

    /// Construct an `Error` placeholder expression — used when sema
    /// has already reported a diagnostic on this node but wants to
    /// keep walking the rest of the tree.
    pub fn error(id: HirNodeId, span: Span, ty: HirType) -> Self {
        Self {
            id,
            span,
            ty,
            kind: HirExprKind::Error,
        }
    }

    /// Invoke `f` on every sub-expression that becomes this expression's value
    /// through a runtime branch choice — the arms of a `Match`, the two
    /// branches of an `If` / `Ternary`, the operands of `??`
    /// ([`HirExprKind::NullCoalesce`]). These are the positions where a value
    /// (e.g. a `new T()`) *flows out* as the conditional's result, so it
    /// escapes wherever the conditional does and an escape / arena analysis
    /// must treat each branch as an escape point.
    ///
    /// Exhaustive on [`HirExprKind`] (no wildcard): a new control-flow-by-value
    /// variant breaks the build here, forcing every consumer to decide its
    /// branch set rather than silently treating it as having none — the blind
    /// spot that let an allocation returned through a `match` arm be unsoundly
    /// stack-promoted. A `Block`'s tail result is *not* reported here; it is an
    /// escape point handled at the block level by the walkers themselves.
    pub fn for_each_conditional_branch(&self, mut f: impl FnMut(&HirExpr)) {
        match &self.kind {
            HirExprKind::Ternary(c) | HirExprKind::If(c) => {
                f(&c.then_expr);
                f(&c.else_expr);
            }
            HirExprKind::Match(m) => {
                for arm in &m.arms {
                    f(&arm.body);
                }
            }
            HirExprKind::NullCoalesce(nc) => {
                f(&nc.lhs);
                f(&nc.rhs);
            }

            // No conditional value-branch: the value is not one of these
            // sub-expressions chosen at runtime. Enumerated (no wildcard) so a
            // new control-flow-by-value `HirExprKind` forces a decision above.
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::This
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::Error => {}
        }
    }
}

/// Discriminant of the expression. `Box<HirExpr>` is used
/// everywhere a sub-expression appears to keep variant size small.
#[derive(Debug, Clone)]
pub enum HirExprKind {
    // === Literals (type lives on HirExpr.ty) ===
    IntLiteral(i64),
    FloatLiteral(f64),
    BoolLiteral(bool),
    CharLiteral(char),
    /// Interned string. Actual bytes live on `HirProgram.strings`.
    StringLiteral(StringId),
    /// `null` — the containing `HirExpr.ty` describes what kind of
    /// null (nullable pointer, option-like, …).
    NullLiteral,

    // === Variable references ===
    /// Read a local binding.
    Local(LocalId),
    /// Read a parameter.
    Param(ParamId),
    /// Read a top-level `let` / `const` global. Distinct variant
    /// from [`HirExprKind::Local`] so globals don't share a sentinel
    /// local id. Codegen looks up the backing LLVM global by the
    /// name registered in `preregister_ids`.
    Global(GlobalId),
    /// `receiver.field` where `field` is the i-th declared field of
    /// the class/struct whose id is `origin`.
    Field(HirFieldExpr),
    /// `receiver?.field` — null-guarded field access. Distinct from
    /// [`HirExprKind::Field`] so codegen can emit the
    /// `if receiver == null then null else load` guard explicitly.
    /// Shares the same shape as [`HirFieldExpr`].
    SafeField(HirFieldExpr),
    /// `receiver[idx]` — array / pointer indexing.
    Index(HirIndexExpr),
    /// `Namespace::name` — enum variant or associated constant.
    ScopedPath {
        namespace: TypeId,
        name: String,
    },
    /// `Enum::Variant(payload…)` — construct a payload-carrying variant.
    /// `variant_index` / `discriminant` are stamped by sema; `payload`
    /// holds the already-lowered, type-checked field expressions. Codegen
    /// builds the `{ tag, storage }` value, sets the tag, and stores the
    /// payload into the variant's slice of the inline union.
    EnumCtor {
        enum_ty: TypeId,
        variant_index: u32,
        discriminant: i64,
        payload: Vec<HirExpr>,
    },
    /// `this` / `self`.
    This,

    // === Operators (partitioned by family) ===
    ArithBinary(HirArithBinary),
    CmpBinary(HirCmpBinary),
    /// Short-circuit `&&` / `||`. Kept separate because codegen must
    /// emit branching, unlike the eager `BitBinary`.
    LogicBinary(HirLogicBinary),
    BitBinary(HirBitBinary),
    RangeBinary(HirRangeBinary),
    /// First-class concatenation of `String`-typed parts. Replaces the
    /// AST's `Binary(Add, String, …)` overload and absorbs
    /// `StringInterpolation`.
    StringConcat {
        parts: Vec<HirExpr>,
    },
    Unary(HirUnaryExpr),

    // === Calls ===
    /// Target already resolved by sema — codegen does no additional
    /// name lookup.
    Call(HirCallExpr),

    // === Allocation (storage chosen by sema / pass5) ===
    /// Allocate on the stack (alloca). Dropped at function return.
    StackAlloc(HirAllocation),
    /// Allocate in an arena scope.
    ArenaAlloc(HirArenaAllocation),
    /// malloc'd; refcount-init emitted elsewhere for shared allocations.
    HeapAlloc(HirAllocation),
    /// `shared<T>` — reference-counted allocation via `axle_shared_alloc`.
    /// The runtime prepends a 16-byte `{strong, weak}` header before user
    /// data; dropping decrements the strong count and frees when it hits 0.
    SharedAlloc(HirAllocation),
    /// `malloc<T>(count)` — typed-count array allocation.
    MallocArray(HirMallocArray),
    /// Struct literal: `StructName { field: value, … }`.
    StructInit(HirStructInit),
    /// `[a, b, c]` array literal.
    ArrayInit(Vec<HirExpr>),
    /// `T[count]` / `T[count](value)` typed-array constructor (the
    /// surface form is normalised in the parser — see
    /// `axle_ast::ExpressionKind::ArrayRepeat`). The HIR type is
    /// `HeapOwned<elem>` because sema heap-allocates these arrays
    /// rather than letting them inflate the caller's stack frame.
    ///
    /// `uninit_ok` is set by the `uninit_alloc` sema transform when
    /// the allocation is provably overwritten in full by an
    /// immediately-following `for (i of 0..count) arr[i] = …` loop
    /// before any read of `arr` — codegen can then skip the
    /// zero-fill and emit `malloc` instead of `calloc`/`memset`.
    /// Default is `false` (conservative): every fresh ArrayRepeat
    /// keeps zero-init semantics until the transform proves it safe
    /// to drop.
    ArrayRepeat {
        value: Box<HirExpr>,
        count: Box<HirExpr>,
        uninit_ok: bool,
        /// Routing strategy finalised by
        /// `axle_sema::hir_builder::analysis::alloc_routing::decide_array_repeat`.
        /// Codegen dispatches the alloc + fill emission on this variant.
        strategy: crate::HirAllocStrategy,
    },
    /// `(a, b)` tuple literal.
    TupleInit(Vec<HirExpr>),
    /// `tuple.N` — read element `index` of a tuple value. `index` is
    /// validated in bounds against the base's `HirType::Tuple` arity
    /// during lowering, so codegen can `extractvalue` unconditionally.
    TupleAccess {
        base: Box<HirExpr>,
        index: u32,
    },

    // === Control flow as expression ===
    Block(Box<crate::stmt::HirBlock>),
    If(HirConditional),
    Ternary(HirConditional),
    Match(HirMatch),
    /// `lhs ?? rhs` — null coalesce. Evaluates `lhs` once; when it
    /// is non-null, returns it as-is, otherwise evaluates and
    /// returns `rhs`. Sema requires `lhs` to be pointer-like
    /// (HeapOwned / HeapShared / Borrow / Nullable / class type).
    /// Codegen lowers to a diamond with the null check and a phi
    /// at the merge so `lhs` is evaluated exactly once.
    NullCoalesce(HirNullCoalesce),

    // === Assignment (also expression position) ===
    Assign(HirAssignExpr),
    /// Compound `x += 1` / `x |= 1`. Sema classifies `op` as either
    /// the arithmetic family (`+=`, `-=`, …) or the bitwise family
    /// (`|=`, `&=`, `^=`, `<<=`, `>>=`); both branches share the
    /// read-modify-write codegen path so side-effecting subexpressions
    /// in the target (e.g. `arr[f()] |= 1`) are evaluated exactly once.
    Compound(HirCompoundExpr),
    /// `x++`, `x--`, `++x`, `--x`.
    IncDec(HirIncDecExpr),

    // === Memory ===
    Deref(Box<HirExpr>),
    AddrOf(Box<HirExpr>),
    /// Compiler-inserted: increment refcount when a `shared<T>` value
    /// is stored into a collection. `class_id` is the resolved
    /// `User(class)` peeled from `inner.ty` at construction time;
    /// `None` when the shared payload has no registered class
    /// (e.g. primitive-shared, not currently producible). Codegen
    /// reads the field directly instead of peeling `inner.ty`.
    RefcountInc {
        class_id: Option<TypeId>,
        inner: Box<HirExpr>,
    },
    /// Compiler-inserted: decrement refcount when a `shared<T>` value
    /// leaves a collection. See [`Self::RefcountInc`] for the
    /// `class_id` contract.
    RefcountDec {
        class_id: Option<TypeId>,
        inner: Box<HirExpr>,
    },
    /// `Shared::wrap(own x)` — consume an `own T` allocation and
    /// move its payload into a freshly-allocated refcounted slot
    /// (`axle_shared_alloc(sizeof T)` + memcpy + `libc::free` on
    /// the original heap buffer). The inner expression's type
    /// becomes `Consumed` in the ownership flow lattice ; the
    /// result type is `Shared<T>`.
    ShareOwned(Box<HirExpr>),
    /// `Shared::try_unwrap(s)` — speculative `axle_refcount_decrement`
    /// returning `Nullable<own T>` : on the `count == 1` branch
    /// the runtime gives ownership back to the caller (memcpy the
    /// payload into a fresh `libc::malloc` buffer and release the
    /// refcount header). On any other branch the dec is undone via
    /// `axle_refcount_increment` and the result is `Nullable::None`.
    TryUnwrapShared(Box<HirExpr>),
    /// `Shared::downgrade(s)` — create a `Weak<T>` aliasing the same
    /// refcount block (`axle_shared_downgrade`, bumps the weak count).
    /// The operand stays a live `Shared<T>` (not consumed); the result
    /// type is `Weak<T>` = `HeapWeak(T)`.
    Downgrade(Box<HirExpr>),
    /// `Weak::upgrade(w)` — recover a `Shared<T>` if the payload is
    /// still alive (`axle_weak_upgrade`: CAS-bump strong iff non-zero,
    /// else null). Consumes nothing; the result type is
    /// `Nullable<Shared<T>>`.
    UpgradeWeak(Box<HirExpr>),
    /// Compiler-inserted scope-exit drop of a `Weak<T>` local
    /// (`axle_weak_decrement` — release a weak ref, free the block when
    /// it was the last). Distinct from `RefcountDec` (which decrements
    /// the strong count and runs the dtor at zero).
    WeakDec(Box<HirExpr>),

    // === Cast / type-check ===
    Cast(HirCastExpr),
    TypeCheck(HirTypeCheck),

    // === Concurrency ===
    Spawn(Box<HirExpr>),
    AsyncBlock(Box<crate::stmt::HirBlock>),
    Await(HirAwait),
    /// `task.isAlive()` — non-consuming liveness peek on a
    /// `Task<T>` handle. Lowered by sema's Task-method dispatch;
    /// codegen emits the `axle_task_is_alive` runtime call.
    TaskIsAlive(Box<HirExpr>),
    /// Non-driving readiness peek on a `Task<T>` / `Future<T>`
    /// handle — the re-entry guard the async-lowering transform
    /// plants before every suspension consume, and nothing else.
    /// Codegen emits the `axle_future_is_done` runtime call.
    FutureIsDone(Box<HirExpr>),
    /// `future.timeout(ms)` — resolve-with-deadline, or throw
    /// `TimeoutException` on expiry. Minted by sema's Future-method
    /// dispatch; typed as the future's payload `T`.
    AwaitTimeout(HirAwaitTimeout),
    /// Call site of an `async fn` after the async-lowering transform:
    /// allocate the coroutine frame, move the evaluated `args` into
    /// its parameter fields, and register `resume` with the runtime
    /// (`axle_coro_create`) — the body does NOT run here. Typed
    /// `Future<T>`. Minted exclusively by `async_lowering`; the
    /// pre-transform HIR carries a plain `Call`.
    CoroCreate(HirCoroCreate),

    // === Lambdas ===
    /// Lambda body lives on `HirProgram.lambdas[id]`.
    Lambda(LambdaId),

    // === Error recovery ===
    /// Sema emitted a diagnostic on this node but kept the tree
    /// walkable. Codegen should not see this in a valid
    /// [`crate::TypedProgram`].
    Error,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{BuiltinId, FunctionId, ImportId, MethodId};

    #[test]
    fn construct_int_literal() {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        assert!(matches!(e.kind, HirExprKind::IntLiteral(42)));
        assert_eq!(e.ty, HirType::I32);
    }

    #[test]
    fn construct_error_placeholder() {
        let e = HirExpr::error(HirNodeId::new(1), Span::dummy(), HirType::Unit);
        assert!(matches!(e.kind, HirExprKind::Error));
    }

    #[test]
    fn call_target_variants() {
        let _ = HirCallTarget::Function(FunctionId::new(0));
        let _ = HirCallTarget::Method {
            class: TypeId::new(1),
            method: MethodId::new(2),
        };
        let _ = HirCallTarget::Builtin(BuiltinId::new(3));
        let _ = HirCallTarget::Constructor(TypeId::new(4));
        let _ = HirCallTarget::Lambda(LocalId::new(5));
        let _ = HirCallTarget::Import(ImportId::new(6));
    }

    #[test]
    fn lvalue_local_roundtrip() {
        let lv = HirLValue::Local(LocalId::new(3));
        if let HirLValue::Local(id) = lv {
            assert_eq!(id, LocalId::new(3));
        } else {
            panic!("expected Local");
        }
    }
}
