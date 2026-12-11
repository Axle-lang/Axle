//! `HirExpr` — typed expression nodes produced by sema and consumed
//! by codegen / memory analyses.
//!
//! Every [`HirExpr`] carries:
//! - `id: HirNodeId` — stable identifier, distinct from AST NodeId.
//! - `span: Span` — source location (may be anonymous for synthesised nodes).
//! - `ty: HirType` — **always present**, never `Option`. Sema
//!   guarantees completeness before handing the HIR downstream.
//! - `kind: HirExprKind` — the variant.
//!
//! Notable design choices:
//!
//! - Literals carry their classified type implicitly via `ty`, but the
//!   variant name still names the primitive kind (`IntLiteral(i128)`,
//!   `FloatLiteral(f64)`, …).
//! - Binary operators are split per family (`ArithBinary`, `CmpBinary`,
//!   `LogicBinary`, `BitBinary`, `RangeBinary`). String concatenation
//!   is a first-class variant (`StringConcat`), not an overloaded
//!   `Add`.
//! - Allocation is split by storage (`StackAlloc`, `ArenaAlloc`,
//!   `HeapAlloc`, `NewArray`). Codegen dispatches on the variant;
//!   it doesn't re-derive the decision.
//! - A call's target is an enum ([`HirCallTarget`]) already resolved by
//!   sema — function / method / builtin / constructor / lambda / import.
//!
//! The payload structs (`HirArithBinary`, `HirCallExpr`, …) live in `payloads`;
//! the call-site enum and lvalue shape live in `call_target`. Both are
//! re-exported here so consumers keep their `use
//! axle_hir::expr::HirArithBinary` etc. imports unchanged.

mod access_bytes;
mod aggregate_flow;
mod allocation;
mod arena_placement;
mod arg_mem;
mod branching;
mod buffer_scalar;
mod call_effect;
mod call_target;
mod closure;
mod count_proof;
mod effect;
mod evaluation;
mod field_leaves;
mod field_write;
mod float_width;
mod hand_off;
mod int_extremum;
mod new_array;
mod payloads;
mod place_root;
mod predicates;
mod project;
mod projection_root;
mod pure_leaf;
mod realloc;
mod roundtrip;
mod runs_apart;
mod signedness;
mod slot_fill;
mod storage_origin;
mod store_shape;
mod trivial_leaf;
mod unwind_edge;
mod value_children;
mod vector_op;
mod vector_shape;
mod writes;

pub use access_bytes::{AccessBytes, ProvenAlign};
pub use aggregate_flow::AggregateFlow;
pub use allocation::AllocationShape;
pub use buffer_scalar::BufferScalar;
pub use call_effect::{BufferElementCount, CallEffect, CallReturn, CallerBuffers, TailPosition};
pub use call_target::{HirCallTarget, HirLValue};
pub use closure::{
    Capture, CaptureMode, CaptureSource, ClosureEnvLayout, EnvTier, HirClosure, OwnedEnvField,
};
pub use effect::NodeEffect;
pub use field_write::FieldWrite;
pub use int_extremum::IntExtremum;
pub use payloads::{
    ArgHandover, CompoundOp, CountSource, FieldReceiverStorage, HandedRelease, HirAllocation,
    HirArenaAllocation, HirArithBinary, HirArrayLen, HirArraySegment, HirAssignExpr, HirAwait,
    HirAwaitTimeout, HirBitBinary, HirCallExpr, HirCastExpr, HirCmpBinary, HirCompoundExpr,
    HirConditional, HirCoroCreate, HirFieldExpr, HirFieldInit, HirIncDecExpr, HirIndexExpr,
    HirJoinCreate, HirLayoutQuery, HirLogicBinary, HirMatch, HirMatchArm, HirMatchType,
    HirMatchTypeArm, HirMatchTypePattern, HirNewArray, HirNullCoalesce, HirRangeBinary, HirSpawn,
    HirStructInit, HirTryUnwrap, HirTypeCheck, HirUnaryExpr, IncDecOp, LoadAbiAttrs, SpawnResult,
    SpawnRuntime,
};
pub use place_root::{PlaceStep, PlaceSteps, RootBinding};
pub use project::{ControlFlowRef, LiteralRef, MutationRef, ObjectAllocRef, OperatorRef, PlaceRef};
pub use realloc::{CopyBounds, HirReallocSource};
pub use roundtrip::FoldedRoundTrip;
pub use signedness::{
    BoundsCheckPolicy, HirLenSource, IndexSignedness, NarrowingFit, RangeSignedness,
    RefcountAtomicity, ScalarSignedness,
};
pub use slot_fill::SlotFill;
pub use storage_origin::StorageOrigin;
pub use store_shape::StoreShape;
pub use unwind_edge::{UnwindCleanups, UnwindEdge, UnwindReplay, WithheldLevel};
pub use vector_op::VectorOp;
pub use vector_shape::{VectorElem, VectorShape};
pub use writes::{ExprWrite, WriteReach};

use axle_diagnostics::Span;

use crate::ids::{FunctionId, GlobalId, HirNodeId, LambdaId, LocalId, ParamId, StringId, TypeId};
use crate::stmt::HirBlock;
use crate::ty::HirType;

/// A typed expression node.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirExpr {
    pub id: HirNodeId,
    pub span: Span,
    pub ty: HirType,
    pub kind: HirExprKind,
}

impl HirExpr {
    /// The `ty` of a node is the type of the *value* it yields, so a bounded
    /// slot's type is peeled to its base here: the window belongs to the slot
    /// and is kept by the store, never claimed of a read.
    pub fn new(id: HirNodeId, span: Span, ty: HirType, kind: HirExprKind) -> Self {
        Self {
            id,
            span,
            ty: ty.into_peeled_bounds(),
            kind,
        }
    }

    /// Construct an `Error` placeholder expression — used when sema
    /// has already reported a diagnostic on this node but wants to
    /// keep walking the rest of the tree.
    pub fn error(id: HirNodeId, span: Span, ty: HirType) -> Self {
        Self {
            id,
            span,
            ty: ty.into_peeled_bounds(),
            kind: HirExprKind::Error,
        }
    }

    /// `true` when a diagnostic was already reported for this node, so a check
    /// that reads its type must stay silent instead of cascading a second one.
    ///
    /// A recovery placeholder may advertise `Unit` as its type, and a genuine
    /// `void` call has that same type: the node kind, not the type, tells them
    /// apart, so a `void` value is still refused where a value is required.
    pub fn is_recovery_placeholder(&self) -> bool {
        matches!(self.kind, HirExprKind::Error) || matches!(self.ty, HirType::Error)
    }

    /// Move this node out, leaving an `Error` placeholder that keeps its id and
    /// span, for a rewrite that rebuilds the node around its own content and
    /// writes the result back.
    ///
    /// A placeholder with a fresh or a zero id would be a second node as far as
    /// an id-keyed table is concerned, for as long as it stands.
    pub fn detach(&mut self) -> HirExpr {
        let placeholder = HirExpr::error(self.id, self.span, HirType::Unit);
        std::mem::replace(self, placeholder)
    }
}

/// Discriminant of the expression. `Box<HirExpr>` is used
/// everywhere a sub-expression appears to keep variant size small.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirExprKind {
    // === Literals (type lives on HirExpr.ty) ===
    IntLiteral(i128),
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
    /// `arr.length` — the element count of an array. For a static array
    /// `T[N]` this is the constant `N`; for a dynamic array `T[]` it loads
    /// the `[cap | length]` header. The bounds analysis reads it to prove
    /// `i < arr.length` and elide a dynamic index guard.
    ArrayLen(HirArrayLen),
    /// `Namespace::name` — enum variant or associated constant.
    ScopedPath {
        namespace: TypeId,
        name: String,
    },
    /// `Enum::Variant(payload…)` — construct a payload-carrying variant.
    /// `variant_index` / `discriminant` are stamped by sema; `payload`
    /// holds the already-lowered, type-checked field expressions.
    ///
    /// Codegen builds the `{ tag, storage }` value, sets the tag, and stores
    /// the payload into the variant's slice of the inline union.
    EnumCtor {
        enum_ty: TypeId,
        variant_index: u32,
        discriminant: i64,
        payload: Vec<HirExpr>,
    },
    /// `self` — the method/constructor receiver.
    SelfExpr,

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
    /// `new T[count]` — typed-count array allocation.
    NewArray(HirNewArray),
    /// Struct literal: `StructName { field: value, … }`.
    StructInit(HirStructInit),
    /// `[a, b, c]` array literal — the headerless inline / stack-promotable
    /// form, typed `Array { size: Static(N) }`.
    ArrayInit(Vec<HirExpr>),
    /// `[a, b, c]` array literal **targeting a dynamic `T[]` slot** — a heap
    /// buffer carrying the `[ capacity | length ]` header exactly like
    /// `new T[n]`, typed `Array { size: Dynamic }` so it flows into a
    /// `T[]` parameter / return / field and is bounds-checked off the header.
    ///
    /// Sema (`hir_builder::expr::mem::collections`) produces this only when the
    /// target type is `Array { size: Dynamic }`; codegen allocates via
    /// `mem::new_array` (count = element count) and stores each element.
    ///
    /// The owning local is freed once at scope exit via the dynamic-array
    /// `FreeArray` / `DropArray` path (`hir_passes::drop_insertion`).
    HeapArrayInit {
        elements: Vec<HirExpr>,
        /// Allocation tier, finalised by
        /// `axle_sema_passes::hir_analyses::alloc_routing`. Always a libc/huge heap
        /// tier (never stack) — a headerless stack buffer could not carry the
        /// `[ capacity | length ]` header the `T[]` contract requires.
        strategy: crate::HirAllocStrategy,
    },
    /// `T[count]` / `T[count](value)` typed-array constructor (the
    /// surface form is normalised in the parser — see
    /// `axle_ast::ExpressionKind::ArrayRepeat`). The HIR type is
    /// `HeapOwned<elem>` because sema heap-allocates these arrays
    /// rather than letting them inflate the caller's stack frame.
    ///
    /// `uninit_ok` is set by the `unzeroed_alloc` sema transform when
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
        /// `axle_sema_passes::hir_analyses::alloc_routing::strategy::decide_array_repeat`.
        /// Codegen dispatches the alloc + fill emission on this variant.
        strategy: crate::HirAllocStrategy,
        /// The repeating fill byte when `value` is a byte-replicable
        /// constant (`Some(b)` ⇒ the buffer is filled with a single
        /// `memset` of `b`), or `None` when the fill is not
        /// byte-replicable (codegen emits the open-coded element loop
        /// over `value`) or is elided (`uninit_ok`).
        ///
        /// Stamped by `alloc_routing` alongside `strategy` so codegen reads the
        /// byte instead of re-classifying the lowered value — one
        /// byte-replicability decision, no sema↔codegen drift (CONV-001).
        fill_byte: Option<u8>,
        /// `true` when this buffer flows into a dynamic `T[]` (`Array { size:
        /// Dynamic, .. }`) slot — a class field, or any place whose
        /// bounds-check and free assume the `[ capacity | length ]` header
        /// (`ARRAY_HEADER_SIZE`) that `new T[n]` writes.
        ///
        /// Stamped by `hir_builder` at the store site (an inline `T[N]` is
        /// otherwise headerless / stack-promoted, so a `FreeArray` on the field
        /// would free `ptr - 16` on a buffer with no header — heap corruption).
        /// When set, `alloc_routing` forces the libc-heap tier (never stack /
        /// calloc) and codegen lays out the header exactly like `new T[n]`,
        /// returning the user pointer past it.
        ///
        /// Default `false`: a local `let x = T[N]` stays headerless (its
        /// `HeapOwned<T>` local is freed at `ptr`).
        headered: bool,
        /// What sema proved about `count`, which decides the two guards the
        /// headered path emits (the sign test and the size-overflow trap). Written
        /// through [`HirExprKind::set_array_count_proof`] by
        /// `hir_analyses::array_count_check_downgrade` alone; never serialised, so
        /// a body carried in the stdlib metadata arrives with both guards and is
        /// re-stamped by the compile that consumes it. Boxed, as on
        /// [`HirNewArray`], so the two counted allocations hold one proof the
        /// same way.
        #[serde(skip)]
        count_proof: Box<crate::ArrayCountProof>,
        /// What the buffer holds when the allocator hands it back: `Zeroed` when
        /// the fill is the zero byte the allocation itself provides, `Unzeroed`
        /// when a later fill covers every slot or `unzeroed_alloc` elided it.
        /// Written through [`HirExprKind::set_array_repeat_data_init`] by
        /// `hir_analyses::alloc_routing` alone, beside `fill_byte`; never
        /// serialised, so a body carried in the stdlib metadata arrives `Zeroed`
        /// (the conservative answer) and is re-stamped by the compile that
        /// consumes it.
        #[serde(skip)]
        data_init: crate::program::DataInit,
    },
    /// `[a, ...b, c]` / `a + b` / `a.concat(b)` — build a fresh
    /// runtime-sized heap `T[]` (`Array { size: Dynamic }`) by
    /// concatenating segments. Total length is computed at run time (each
    /// [`HirArraySegment::Spread`] contributes its source's header length).
    ///
    /// Codegen allocates via `mem::new_array_core` (the same
    /// header-bearing runtime-count path `new T[n]` uses), copies each
    /// segment in order, and returns the user pointer past the header.
    ///
    /// Freed once at scope exit by `drop_insertion` (element cleanup
    /// classified off the element type).
    ArrayConcat {
        segments: Vec<HirArraySegment>,
        /// Alloc tier, finalised by
        /// `alloc_routing::strategy::decide_array_concat`. Always a
        /// header-bearing heap tier; the libc-vs-huge choice is a runtime
        /// decision inside `new_array_core` (total size is not a
        /// compile-time constant when a spread is present).
        strategy: crate::HirAllocStrategy,
        /// `Some(class)` when the element type is `Shared<U>`
        /// (U = User(class)): codegen emits one `RefcountInc(class)` per
        /// copied slot (co-own), balanced by the result array's per-element
        /// `RefcountDec` at teardown. `None` for scalar / borrowed `string`
        /// / trait-object elements (plain copy). Stamped by `hir_builder` —
        /// codegen never peels the element type to re-derive it (CONV-001).
        copy_inc: Option<TypeId>,
        /// Atomic vs. plain shape of the per-slot `copy_inc` increment.
        /// Carries the same class-wide fact as [`Self::RefcountInc`]'s field
        /// and is stamped by the same `hir_analyses::thread_locality` pass,
        /// so a slot's co-owning inc and the balancing per-element
        /// `ArrayElementCleanup::RefcountDec` at teardown always emit the
        /// same shape.
        #[serde(default)]
        atomicity: RefcountAtomicity,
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
    Block(Box<HirBlock>),
    /// `c ? a : b` — the only conditional in value position. An `if` in
    /// value position is lowered to this same variant by the front-end;
    /// the statement form lives in `HirStmtKind::If`.
    ///
    /// There is no expression-level `If` variant: every conditional value is a
    /// `Ternary`, so a walker handles one shape, not two.
    Ternary(HirConditional),
    Match(HirMatch),

    /// `match type <T> { … }` — compile-time type switch, resolved by
    /// sema before codegen (folded at lowering when concrete, or at
    /// instantiation in a generic body). A residual one reaching codegen
    /// is an internal error.
    MatchType(HirMatchType),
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
        /// Atomic vs. plain increment shape. Defaults to
        /// [`RefcountAtomicity::Atomic`] (correct for every class);
        /// stamped [`RefcountAtomicity::Plain`] by
        /// `axle_sema_passes::hir_analyses::thread_locality` for a class whose
        /// `Shared<T>` handle is proven to never cross a `spawn`.
        #[serde(default)]
        atomicity: RefcountAtomicity,
        /// Whether the operand's pointer may be null, so codegen keeps the
        /// `ptr != null` guard. Stamped by whichever sema pass builds the node,
        /// through [`crate::PointerNullability::of_operand`]; the default
        /// keeps the guard.
        #[serde(default)]
        nullability: crate::PointerNullability,
    },
    /// Compiler-inserted: decrement refcount when a `shared<T>` value
    /// leaves a collection. See [`Self::RefcountInc`] for the
    /// `class_id` / `atomicity` contract.
    RefcountDec {
        class_id: Option<TypeId>,
        inner: Box<HirExpr>,
        #[serde(default)]
        atomicity: RefcountAtomicity,
        /// See [`Self::RefcountInc`]'s field of the same name. The decrement is
        /// where an unguarded null actually bites: a `Shared<T>` field the
        /// constructor never wrote is torn down on every instance.
        #[serde(default)]
        nullability: crate::PointerNullability,
        /// Whether this decrement can be the one that frees the object —
        /// [`crate::LastDrop`], stamped by `drop_insertion` from the release
        /// order of the frame that emits it. Read by codegen's
        /// `alloc::refcount::dec`, which emits the drop diamond only when
        /// nothing rules this site out.
        #[serde(default)]
        last_drop: crate::LastDrop,
    },
    /// `share x` — consume an `own T` allocation and
    /// move its payload into a freshly-allocated refcounted slot
    /// (`axle_shared_alloc(sizeof T)` + memcpy + `libc::free` on
    /// the original heap buffer). The inner expression's type
    /// becomes `Consumed` in the ownership flow lattice ; the
    /// result type is `Shared<T>`.
    ShareOwned(Box<HirExpr>),
    /// `unshare s` — speculative `axle_refcount_decrement`
    /// returning `Nullable<own T>` : on the `count == 1` branch
    /// the runtime gives ownership back to the caller (memcpy the
    /// payload into a fresh `libc::malloc` buffer and release the
    /// refcount header). On any other branch the surviving holders own the
    /// object, the decrement stands (there is no restore-increment) and the
    /// result is `Nullable::None`.
    TryUnwrapShared(Box<HirTryUnwrap>),
    /// `downgrade s` — create a `Weak<T>` aliasing the same
    /// refcount block (`axle_shared_downgrade`, bumps the weak count).
    /// The operand stays a live `Shared<T>` (not consumed); the result
    /// type is `Weak<T>` = `HeapWeak(T)`.
    Downgrade(Box<HirExpr>),
    /// `upgrade w` — recover a `Shared<T>` if the payload is
    /// still alive (`axle_weak_upgrade`: CAS-bump strong iff non-zero,
    /// else null). Consumes nothing; the result type is
    /// `Nullable<Shared<T>>`.
    UpgradeWeak(Box<HirExpr>),
    /// Compiler-inserted scope-exit drop of a `Weak<T>` local
    /// (`axle_weak_decrement` — release a weak ref, free the block when
    /// it was the last). Distinct from `RefcountDec` (which decrements
    /// the strong count and runs the dtor at zero).
    WeakDec(Box<HirExpr>),

    /// `sizeof<T>()` / `offsetof(T, field)` — a compile-time measurement
    /// of a type's layout, typed `i64`.
    ///
    /// It survives to codegen rather than folding in sema **because the
    /// number is the target's, not the compiler's**: the struct is laid
    /// out by LLVM from the module's datalayout, and computing the same
    /// bytes on the sema side would be a second table to keep in step
    /// with the one that actually decides.
    ///
    /// Sema's job is to say *which* type may be measured at all (E0752) — a
    /// promise nothing outside the program may read is not a number a program
    /// may write down.
    LayoutQuery(HirLayoutQuery),

    // === Cast / type-check ===
    Cast(HirCastExpr),
    TypeCheck(HirTypeCheck),

    // === Concurrency ===
    /// A launch carrying the runtime it reaches — `spawn f(args)` (a pooled
    /// stack) or `Thread::run(f, args…)` (an OS thread). See [`SpawnRuntime`].
    Spawn(HirSpawn),
    AsyncBlock(Box<HirBlock>),
    /// `await t` — the single consumption verb for a `Future<T>` handle,
    /// whatever backing minted it. A `Thread` is consumed with `.join()`;
    /// `await` on one is E0719, so no `Await` over a thread handle lowers.
    Await(HirAwait),
    /// Non-driving readiness peek on a `Future<T>` handle — `true` once
    /// consuming it would not block. The re-entry guard the async-lowering
    /// transform plants before every suspension consume, and nothing else.
    ///
    /// A handle this thread's table does not hold answers *ready* — a waiting
    /// guard would re-poll forever, and the consume raises the miss — while
    /// liveness answers it *alive* when it names the running task itself. So
    /// [`HirExprKind::HandleIsAlive`] is a second node, not this one negated.
    HandleIsDone(Box<HirExpr>),
    /// `t.isAlive()` — non-driving liveness peek on a `Future<T>` handle:
    /// `true` while the handle is still owed a result, `false` once it has
    /// settled or been consumed. Minted by the `Future` method dispatch.
    HandleIsAlive(Box<HirExpr>),
    /// `t.timeout(ms)` — resolve-with-deadline, or throw
    /// `TimeoutException` on expiry. It reaches the coroutine backing only;
    /// a stackful entry raises the runtime's `IllegalStateException` shape.
    /// Minted by sema's Future-method dispatch; typed as the handle's payload `T`.
    AwaitTimeout(HirAwaitTimeout),
    /// Call site of an `async fn` after the async-lowering transform:
    /// allocate the coroutine frame, move the evaluated `args` into
    /// its parameter fields, and register `resume` with the runtime
    /// (`axle_coro_create`) — the body does NOT run here. Typed
    /// `Future<T>`. Minted exclusively by `async_lowering`; the
    /// pre-transform HIR carries a plain `Call`.
    CoroCreate(HirCoroCreate),
    /// `Async::all(futures)` / `await all futures`'s mint half — register a
    /// joined entry and return its `Future<T[]>` handle without
    /// suspending. Storable, passable, awaitable later exactly like any
    /// other `Future` handle (no dedicated consume node: the ordinary
    /// `Await` and `AwaitTimeout` nodes consume it, since it is a real handle
    /// in the shared handle space).
    ///
    /// Minted by sema recognising the `Async::all` static method or the
    /// `await all` sugar; never re-derived by codegen (CONV-001).
    JoinCreate(HirJoinCreate),

    // === Lambdas ===
    /// Lambda body lives on `HirProgram.lambdas[id]`. A non-capturing
    /// lambda is hoisted to a top-level `HirFunction` by
    /// `hir_builder::expr::ctrl::lambda` and this node is rewritten to
    /// [`HirExprKind::FnValue`]; a `Lambda` surviving into a function body
    /// is a capturing/rejected one and never reaches codegen.
    Lambda(LambdaId),
    /// A first-class function value: the address of a top-level function
    /// (a hoisted non-capturing lambda, or a named function referenced as a
    /// value). Typed `HirType::Function(sig)`. Codegen lowers it to the
    /// function pointer; an [`HirCallTarget::Indirect`] over it is an
    /// indirect call.
    FnValue(FunctionId),
    /// A **capturing** lambda value. The hoisted body lives at
    /// `HirClosure::fid`; the ordered capture set and the environment tier
    /// are stamped by sema. Typed `HirType::Function(sig)`. Codegen builds
    /// the environment (each capture read in this — the creating — frame),
    /// then assembles the fat `{ code, env }` value. A non-capturing lambda
    /// stays [`Self::FnValue`].
    Closure(closure::HirClosure),
    /// Inside a hoisted closure body: read the `i`-th capture out of the
    /// current function's environment (the trailing `ptr env` parameter).
    /// A leaf — the environment field type comes from the function's
    /// `closure_env` layout. Minted only by the lambda-hoist body rewrite;
    /// never appears in a creating frame.
    EnvCapture(u32),

    // === Cache ===
    /// Bring the line the inner place expression addresses into cache, and
    /// yield nothing.
    ///
    /// The inner expression is *addressed, never loaded*: codegen computes its
    /// element address and hands it to `llvm.prefetch`. It carries no bounds
    /// guard for the same reason — a prefetch of an out-of-range address is
    /// architecturally a no-op, so the guard would cost a branch to prevent
    /// nothing. What keeps the address sane is the pass that mints it, which
    /// clamps the lookahead into the receiver's own range.
    ///
    /// Minted only by `hir_passes::gather_prefetch`, never written by a user:
    /// the premise is proven, not annotated.
    ///
    /// **It has no effect of its own**, and that is what an analysis reads
    /// from the node: it reads no value, writes nothing, allocates nothing and
    /// runs no user code. A visitor tracking effects, ownership, escapes or
    /// frees therefore gives it an empty arm and lets the descent reach its
    /// address expression like any other child.
    Prefetch(Box<HirExpr>),

    // === Error recovery ===
    /// Sema emitted a diagnostic on this node but kept the tree
    /// walkable. Codegen should not see this in a valid
    /// [`crate::program::HirProgram`].
    Error,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{BuiltinId, FunctionId, ImportId, MethodId};

    #[test]
    fn test_recovery_placeholder_unit_typed_error_node_is_one_and_void_value_is_not() {
        let placeholder = HirExpr::error(HirNodeId::new(1), Span::dummy(), HirType::Unit);
        let typed_error = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::Error,
            HirExprKind::IntLiteral(0),
        );
        let void_value = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::IntLiteral(0),
        );
        assert!(placeholder.is_recovery_placeholder());
        assert!(typed_error.is_recovery_placeholder());
        assert!(!void_value.is_recovery_placeholder());
    }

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
        let _ = HirCallTarget::Indirect(Box::new(HirExpr::error(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
        )));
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

    const DETACHED_ID: u32 = 5;
    const DETACHED_VALUE: i128 = 7;

    /// The rewrite that calls `detach` rebuilds the node around the content it
    /// took. The placeholder left behind keeps the id, because an id-keyed table
    /// would otherwise see a second node where there is one.
    #[test]
    fn test_detach_takes_the_content_and_leaves_an_error_under_the_same_id() {
        let mut expr = HirExpr::new(
            HirNodeId::new(DETACHED_ID),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(DETACHED_VALUE),
        );
        let original_span = expr.span;
        let taken = expr.detach();
        assert!(matches!(
            taken.kind,
            HirExprKind::IntLiteral(DETACHED_VALUE)
        ));
        assert_eq!(taken.ty, HirType::I32);
        assert_eq!(taken.id, HirNodeId::new(DETACHED_ID));
        assert_eq!(taken.span, original_span);
        assert!(matches!(expr.kind, HirExprKind::Error));
        assert_eq!(expr.id, HirNodeId::new(DETACHED_ID));
        assert_eq!(expr.span, original_span);
        assert_eq!(expr.ty, HirType::Unit);
    }
}
