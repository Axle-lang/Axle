//! `RefcountInc` / `RefcountDec` lowering — increment / decrement the
//! strong count of a `shared<T>` heap pointer.
//!
//! The strong count lives in the 16-byte header
//! ([`SHARED_HEADER_SIZE`](axle_common::limits::SHARED_HEADER_SIZE)) that
//! `axle_shared_alloc` places immediately **before** the user pointer:
//! `[ strong: AtomicU32 | weak: AtomicU32 | size: u64 ]`. The `strong`
//! field is at offset 0, so `user_ptr - SHARED_HEADER_SIZE` is the address
//! of the `i32` strong count. Every node stamps a
//! [`RefcountAtomicity`](axle_hir::RefcountAtomicity) — sema's
//! `hir_analyses::thread_locality` decides, this module only transcribes
//! (CONV-001):
//!
//! * [`RefcountAtomicity::Atomic`] — inline guarded `atomicrmw`, reproducing
//!   the runtime orderings (`axle_runtime/src/refcount.rs`): increment
//!   `atomicrmw add … monotonic` (Relaxed); decrement `atomicrmw sub … release`
//!   (Release), with a last-drop `fence(Acquire)` before the destructor.
//! * [`RefcountAtomicity::Plain`] — a class proven never to cross a `spawn`:
//!   plain `load` + `add`/`sub` + `store`, no last-drop fence (no other thread
//!   can observe or race the count).
//!
//! Both shapes keep the same null no-op / overflow-underflow-abort guards
//! and the same last-drop diamond:
//!
//! ```text
//!     %prev = <atomicrmw sub … release | load+sub+store> ptr %strong, i32 1
//!     %is_zero = icmp eq i32 %prev, 1
//!     br i1 %is_zero, label %rc.drop, label %rc.end
//! rc.drop:
//!     fence acquire                        ; Atomic only
//!     call void @T::__dtor(ptr %p)        ; if T has a dtor
//!     call void @axle_shared_free(ptr %p)
//!     br label %rc.end
//! rc.end:
//!     ; control resumes here
//! ```
//!
//! The `axle_refcount_*` runtime symbols remain the cold cross-FFI fallback;
//! the inline path is the only one codegen emits.

use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::{AtomicOrdering, AtomicRMWBinOp};

use axle_codegen_kernel::atomics::SyncScope;
use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Addr, Cond};
use axle_codegen_kernel::regions::{
    CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels,
};
use axle_common::abi::{fn_name, REFCOUNT_DEC_UNDERFLOW_MSG, REFCOUNT_INC_OVERFLOW_MSG};
use axle_common::limits;
use axle_hir::{HirExpr, HirExprKind, RefcountAtomicity, TypeId};

use super::runtime_call::{emit_runtime_guard, RuntimeCall};
use super::{dtor, ProgramCodegen};
use crate::abi_resolver::runtime_symbol;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::mem::ObjectHeaders;
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::hir_codegen::read;
use crate::labels;

pub(in crate::hir_codegen) use axle_hir::PointerNullability;

/// Strong count the last-drop compares against — i.e. the **pre-decrement**
/// value when the caller held the **last** strong reference and now owns the
/// drop (the subtraction returns the value before it ran, so `1` means the
/// count just reached zero). Sourced from the cross-crate protocol constant
/// (`axle_common::limits`) the runtime's `axle_refcount_decrement` return
/// encodes, so the drop sentinel cannot drift between the two.
pub(in crate::hir_codegen) const REFCOUNT_LAST_DROP: u64 = limits::REFCOUNT_LAST_DROP as u64;

/// The invariant the strong-count slot's width is read under.
const COUNT_IS_AN_INT: &str = "the shared strong count is an integer field";

/// GEP to the strong-count field of a `shared<T>` header. Delegates to
/// the kernel's [`FnBuilder::shared_strong_field`](axle_codegen_kernel), the
/// single owner of the refcount-header field offsets — codegen never
/// hand-writes the header arithmetic.
fn shared_strong_field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
    label: &str,
) -> Result<Addr<'ctx>, CodegenError> {
    Ok(cg.ir().shared_strong_field(user_ptr, label)?)
}

/// `atomicrmw add … monotonic` — the cross-thread-safe increment, a
/// faithful transcription of the runtime `axle_refcount_increment`.
/// `monotonic` is LLVM's spelling of the runtime's `Relaxed`: a
/// strong-count bump needs no ordering of its own — the caller already
/// holds a live strong reference, and the cross-thread happens-before is
/// carried by the decrement's `Release` + the last-drop `Acquire` fence.
fn emit_inc_atomic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strong: Addr<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    Ok(cg.ir().atomicrmw(
        AtomicRMWBinOp::Add,
        strong.ptr(),
        one,
        AtomicOrdering::Monotonic,
        labels::LL_REFCOUNT_INC,
    )?)
}

/// Plain `load` + `add` + `store` — sound only for
/// [`RefcountAtomicity::Plain`] (a class proven to never cross a `spawn`).
fn emit_inc_plain<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strong: Addr<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let cur = cg.ir().load_int_at(strong, labels::LL_REFCOUNT_INC)?;
    let next = cg.ir().int_add(cur, one, labels::LL_REFCOUNT_INC)?;
    cg.ir().store_at(strong, next)?;
    Ok(cur)
}

/// `atomicrmw sub … release` — the cross-thread-safe decrement, a
/// faithful transcription of the runtime `axle_refcount_decrement`.
/// `Release` publishes any writes prior to the drop; the matching
/// `Acquire` fence is emitted by the caller on the last-drop edge.
fn emit_dec_atomic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strong: Addr<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    Ok(cg.ir().atomicrmw(
        AtomicRMWBinOp::Sub,
        strong.ptr(),
        one,
        AtomicOrdering::Release,
        labels::LL_REFCOUNT_DEC,
    )?)
}

/// Plain `load` + `sub` + `store` — sound only for
/// [`RefcountAtomicity::Plain`].
fn emit_dec_plain<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strong: Addr<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let cur = cg.ir().load_int_at(strong, labels::LL_REFCOUNT_DEC)?;
    let next = cg.ir().int_sub(cur, one, labels::LL_REFCOUNT_DEC)?;
    cg.ir().store_at(strong, next)?;
    Ok(cur)
}

/// `RefcountInc { inner, atomicity, .. }` — bump the strong count inline,
/// then return the pointer unchanged.
pub(in crate::hir_codegen) fn refcount_inc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    // A `Borrows` param (proven non-retaining + caller-dominated by
    // `param_rc_convention`) has a net-zero co-ownership inc — read the stamped
    // convention and skip the count bump (sema decides, codegen reads).
    if let HirExprKind::Param(pid) = &inner.kind {
        if cg.param_is_borrows(*pid) {
            return Ok(val);
        }
    }
    let ptr = val.expect_pointer("refcount_inc")?;
    emit_refcount_inc_ptr(cg, atomicity, ptr, nullability)?;
    Ok(val)
}

/// Increment the strong count of an already-materialised refcounted
/// pointer. The raw-pointer sibling of [`refcount_inc`] (which lowers an
/// `HirExpr` first): used where the pointer is already in hand — a
/// `Shared<T>` capture co-owned into a closure environment at capture
/// time. `nullability` gates the guarded `is_null` branch: `MaybeNull`
/// mirrors the runtime no-op on a null `Nullable<Shared<T>>`; `ProvenNonNull`
/// (an operand typed `HeapShared(T)`, never `Nullable`) skips the branch
/// entirely instead of relying on LLVM to fold it away.
///
/// # Errors
/// Propagates the GEP / atomicrmw / guard IR-assembly failures.
pub(in crate::hir_codegen) fn emit_refcount_inc_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    atomicity: RefcountAtomicity,
    ptr: PointerValue<'ctx>,
    nullability: PointerNullability,
) -> Result<(), CodegenError> {
    // Incrementing a null handle is a no-op, so the null path is the branch
    // itself and needs no block: the kernel's guard. Opening it here and
    // closing it below is the shape it exists for — the overflow guard between
    // the two splits the do-path, and a hand-written `br` to a `cont_bb`
    // remembered across that split is where an unterminated block gets left
    // behind.
    let guard = match nullability {
        PointerNullability::MaybeNull => Some(NullGuard::open(
            &cg.ir(),
            ptr,
            NullGuardLabels {
                compare: labels::LL_REFCOUNT_INC_NULL_CMP,
                work: labels::LL_REFCOUNT_INC_DO_BB,
                join: labels::LL_REFCOUNT_INC_CONT_BB,
            },
        )?),
        PointerNullability::NonNull => None,
    };

    let strong = shared_strong_field(cg, ptr, labels::LL_REFCOUNT_STRONG_GEP)?;
    // The count's width comes from the slot the constants are written to, not
    // from a second naming of it here: `limits` states it once, beside the
    // offset it also decides, and the address carries it from there.
    let count_ty = downcast::expect_int_type(strong.holds(), COUNT_IS_AN_INT)?;
    let one = cg.ir().const_exact(count_ty, 1)?;
    let prev = match atomicity {
        RefcountAtomicity::Atomic => emit_inc_atomic(cg, strong, one)?,
        RefcountAtomicity::Plain => emit_inc_plain(cg, strong, one)?,
    };
    // Overflow-abort, mirroring the runtime and `Arc::clone`: a wrap of the
    // strong count from `u32::MAX` to 0 would let the next decrement free
    // still-live data. Unreachable in practice (the live handles would
    // exhaust memory long first), so this is a cold branch never taken.
    let max = cg.ir().const_exact(count_ty, i128::from(u32::MAX))?;
    let ovf = cg
        .ir()
        .int_compare(IntCmp::Eq, prev, max, labels::LL_REFCOUNT_INC_OVF_CMP)?;
    emit_runtime_guard(
        cg,
        ovf,
        labels::LL_REFCOUNT_INC_OVF_PANIC,
        labels::LL_REFCOUNT_INC_OVF_OK,
        labels::LL_REFCOUNT_INC_OVF_ABORT,
        REFCOUNT_INC_OVERFLOW_MSG,
    )?;
    if let Some(guard) = guard {
        guard.close(&cg.ir())?;
    }
    Ok(())
}

/// `RefcountDec { class_id, inner, atomicity }` — emit the conditional drop
/// pattern documented in the module header. Both fields are read directly
/// from the HIR variant (stamped by sema), never re-derived from `inner.ty`.
pub(in crate::hir_codegen) fn refcount_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_id: Option<TypeId>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    // A `Borrows` param never received a co-ownership inc, so its matching dec
    // is net-zero too — skip the count / drop diamond (pairs with the sema
    // `refcount_balance` skip; sema decides, codegen reads).
    if let HirExprKind::Param(pid) = &inner.kind {
        if cg.param_is_borrows(*pid) {
            return Ok(val);
        }
    }
    let ptr = val.expect_pointer("refcount_dec")?;
    emit_refcount_dec_with_drop(cg, ptr, class_id, atomicity, nullability)?;
    Ok(val)
}

/// Decrement the strong count, returning the `i1` "this was the last strong
/// reference" predicate (`prev == 1`), with the same `prev == 0`
/// underflow-abort. `MaybeNull` null-guards so a null `Nullable<Shared<T>>`
/// yields `false` (the runtime returns `0` on null); `ProvenNonNull` (an
/// operand typed `HeapShared(T)`, never `Nullable`) skips the null branch —
/// and its merging φ — entirely.
///
/// The shared prologue of every dec-then-drop site — the single-object drop
/// and the `FreeArray` per-slot walk (through
/// [`emit_refcount_dec_with_drop`]) and the `Shared::try_unwrap` recovery —
/// so the drop sentinel is compared in exactly one place.
///
/// # Errors
/// Propagates the GEP / atomicrmw / guard / φ IR-assembly failures.
pub(in crate::hir_codegen) fn emit_dec_is_last<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
) -> Result<Cond<'ctx>, CodegenError> {
    // The same region the increment opens, and it answers a question, so it is
    // closed with `seal` rather than `close`. The underflow guard below splits
    // the do-path, which is exactly why neither block reaches the φ from here:
    // the guard leaves the builder in its own continuation, and a hand-written
    // φ keyed on the block the region *started* in would name an incoming that
    // is not a predecessor.
    let guard = match nullability {
        PointerNullability::MaybeNull => Some(NullGuard::open(
            &cg.ir(),
            ptr,
            NullGuardLabels {
                compare: labels::LL_REFCOUNT_DEC_NULL_CMP,
                work: labels::LL_REFCOUNT_DEC_DO_BB,
                join: labels::LL_REFCOUNT_DEC_CONT_BB,
            },
        )?),
        PointerNullability::NonNull => None,
    };

    let is_last_do = emit_dec_and_test(cg, ptr, atomicity)?;

    match guard {
        // A skipped null decrement dropped nothing, so the null edge answers
        // `false`.
        Some(guard) => Ok(guard.seal_cond(
            &cg.ir(),
            is_last_do,
            cg.const_bool(false),
            labels::LL_REFCOUNT_IS_LAST_PHI,
        )?),
        // Proven non-null: there is no null edge to join — the do-path
        // comparison is the whole answer.
        None => Ok(is_last_do),
    }
}

/// Decrement the strong count and answer whether this decrement owned the last
/// strong reference.
///
/// Split from [`emit_dec_is_last`] because the null-guarded and the proven
/// non-null paths run exactly this and differ only in what surrounds it — and
/// a second copy is how the underflow guard comes to exist on one path and not
/// the other.
fn emit_dec_and_test<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    atomicity: RefcountAtomicity,
) -> Result<Cond<'ctx>, CodegenError> {
    let strong = shared_strong_field(cg, ptr, labels::LL_REFCOUNT_STRONG_GEP)?;
    let count_ty = downcast::expect_int_type(strong.holds(), COUNT_IS_AN_INT)?;
    let one = cg.ir().const_exact(count_ty, 1)?;
    let prev = match atomicity {
        RefcountAtomicity::Atomic => emit_dec_atomic(cg, strong, one)?,
        RefcountAtomicity::Plain => emit_dec_plain(cg, strong, one)?,
    };
    // Underflow-abort, mirroring the runtime: a decrement past zero would
    // wrap the count to `u32::MAX`, revive freed data and report "not last"
    // so the destructor never runs. In correct codegen the count is always
    // ≥ 1 here (`refcount_balance` pairs every dec with an inc), so this is a
    // cold defence against a compiler-side balance bug, never user-reachable.
    let zero = count_ty.const_zero();
    let uf = cg
        .ir()
        .int_compare(IntCmp::Eq, prev, zero, labels::LL_REFCOUNT_DEC_UF_CMP)?;
    emit_runtime_guard(
        cg,
        uf,
        labels::LL_REFCOUNT_DEC_UF_PANIC,
        labels::LL_REFCOUNT_DEC_UF_OK,
        labels::LL_REFCOUNT_DEC_UF_ABORT,
        REFCOUNT_DEC_UNDERFLOW_MSG,
    )?;
    let sentinel = cg
        .ir()
        .const_exact(count_ty, i128::from(REFCOUNT_LAST_DROP))?;
    Ok(cg
        .ir()
        .int_compare(IntCmp::Eq, prev, sentinel, labels::LL_REFCOUNT_IS_ZERO)?)
}

/// The dec-then-conditional-drop diamond documented in the module header:
/// decrement the strong count and, on the last-strong drop, invoke the
/// class destructor (when `class_id` is `Some` and one is registered)
/// then release the storage via `axle_shared_free`. The single emitter
/// behind `RefcountDec` (single object) and the `FreeArray` per-slot walk
/// (`Shared<U>` element), so the memory-critical last-drop sequence lives
/// in one place and cannot drift between the two.
///
/// # Errors
/// Propagates the decrement / destructor resolution and IR-assembly
/// failures.
pub(in crate::hir_codegen) fn emit_refcount_dec_with_drop<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    class_id: Option<TypeId>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
) -> Result<(), CodegenError> {
    let is_last = emit_dec_is_last(cg, ptr, atomicity, nullability)?;
    // A program that creates no `Weak<T>` (`program_weak_free`, proven by
    // `hir_analyses::shared_weak_usage`) has an always-`1` weak count, so the
    // last strong drop owns the block and releases it with a bare
    // `axle_shared_dealloc` — no atomic weak decrement, no runtime fence. The
    // codegen `Acquire` fence below (Atomic only) still guards the cross-thread
    // strong hand-off, so this changes only *which* free runs, never the
    // synchronisation. Falls back to the weak-aware `axle_shared_free`
    // otherwise (and whenever the analysis is un-run — the safe default).
    let free_role = if read::memory::weak_free_is_program_wide(cg) {
        fn_name::SHARED_DEALLOC
    } else {
        fn_name::SHARED_FREE
    };
    let free_sym = runtime_symbol(free_role)?;

    let guard = CondGuard::open(
        &cg.ir(),
        is_last,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_REFCOUNT_DROP_BB,
            join: labels::LL_REFCOUNT_END_BB,
        },
    )?;
    // Tag the last-strong edge (`is_last == true`) as the cold arm: for
    // aliased `shared<T>` a decrement is usually *not* the last reference, so
    // the destructor + `axle_shared_free` sequence stays off the hot dec path.
    // The `RuntimeErrorGuard` profile puts the weight on the false (continue)
    // edge — the same cold-when-true shape the inc/dec overflow guards in this
    // file already carry.
    branch_weights::attach(cg.md(), guard.branch(), BranchProfile::RuntimeErrorGuard)?;

    // Acquire fence on the last-drop edge, mirroring the runtime's
    // `fence(Acquire)`: it synchronises with every prior release-decrement
    // (this dec used `Release`) so the destructor below reads the latest
    // payload bytes written by sibling threads that dropped their refs —
    // the `Arc::drop` discipline. It sits on this edge alone, so a non-last
    // decrement pays no barrier. `RefcountAtomicity::Plain` never had a
    // cross-thread writer to synchronise with, so the fence is skipped
    // entirely on that path. A fence is void-typed, so it carries no SSA name.
    if atomicity == RefcountAtomicity::Atomic {
        cg.ir().fence(AtomicOrdering::Acquire, SyncScope::System)?;
    }
    // Run the class destructor before releasing the storage —
    // `axle_shared_free` frees the block but never invokes the user dtor,
    // so without this an owning element's RAII resources leak on the last
    // drop.
    if let Some(class_id) = class_id {
        dtor::emit_if_any(cg, class_id, ptr)?;
    }
    RuntimeCall::new(cg, free_sym)
        .arg(ptr)
        .build(labels::LL_REFCOUNT_FREE_CALL)?;
    guard.close(&cg.ir())?;
    Ok(())
}
