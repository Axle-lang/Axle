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
//! * [`RefcountAtomicity::Atomic`] — inline guarded `atomicrmw`,
//!   reproducing the exact memory orderings of the runtime bodies
//!   (`crates/axle_runtime/src/refcount.rs`): increment —
//!   `atomicrmw add … monotonic` (the runtime's `Relaxed`); decrement —
//!   `atomicrmw sub … release` (the runtime's `Release`), with a
//!   last-drop `fence(Acquire)` before the destructor runs.
//! * [`RefcountAtomicity::Plain`] — a class proven to never cross a
//!   `spawn` boundary: plain `load` + `add`/`sub` + `store`, no fence on
//!   the last-drop edge (no other thread can ever observe or race the
//!   count).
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
//! The `axle_refcount_*` runtime symbols stay declared as the cold /
//! cross-FFI fallback; the inline path is the only one codegen emits.

mod nullability;

use super::runtime_call::{emit_runtime_guard, RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::labels;
use axle_codegen_kernel::expect_int;
use axle_common::abi::fn_name;
use axle_common::abi::{REFCOUNT_DEC_UNDERFLOW_MSG, REFCOUNT_INC_OVERFLOW_MSG};
use axle_common::limits::SHARED_HEADER_SIZE;
use axle_hir::{HirExpr, HirExprKind, ParamRcConvention, RefcountAtomicity, TypeId};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::{AtomicOrdering, AtomicRMWBinOp, IntPredicate};

pub(in crate::hir_codegen) use nullability::PointerNullability;

/// Strong count the last-drop compares against — i.e. the **pre-decrement**
/// value when the caller held the **last** strong reference and now owns the
/// drop (the subtraction returns the value before it ran, so `1` means the
/// count just reached zero). The `shared-refcount.md` contract lives here as
/// one named sentinel rather than a bare `1` compared at several drop sites.
pub(in crate::hir_codegen) const REFCOUNT_LAST_DROP: u64 = 1;

/// GEP to the `i32` strong-count field of a `shared<T>` header. The `strong`
/// count is the first header field (offset 0), so the header pointer
/// `user_ptr - SHARED_HEADER_SIZE` **is** the strong-field pointer. The
/// single place the header offset is applied, driven by
/// [`SHARED_HEADER_SIZE`](axle_common::limits::SHARED_HEADER_SIZE) — never a
/// hand-typed `16`.
fn shared_strong_field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let offset: i64 = -(SHARED_HEADER_SIZE as i64);
    let off = cg.context.i64_type().const_int(offset as u64, true);
    // SAFETY: `user_ptr` originates from `axle_shared_alloc`, which places a
    // `SHARED_HEADER_SIZE`-byte header immediately before it; the `strong`
    // AtomicU32 is the first header field (offset 0), so
    // `user_ptr - SHARED_HEADER_SIZE` addresses the strong count and stays
    // within the allocation. inkwell's `build_gep` is `unsafe` only as an API
    // boundary — it emits a non-dereferencing address computation.
    Ok(unsafe {
        cg.mcg
            .builder
            .build_gep(cg.context.i8_type(), user_ptr, &[off], label)?
    })
}

/// `atomicrmw add … monotonic` — the cross-thread-safe increment, a
/// faithful transcription of the runtime `axle_refcount_increment`.
/// `monotonic` is LLVM's spelling of the runtime's `Relaxed`: a
/// strong-count bump needs no ordering of its own — the caller already
/// holds a live strong reference, and the cross-thread happens-before is
/// carried by the decrement's `Release` + the last-drop `Acquire` fence.
fn emit_inc_atomic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strong: PointerValue<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    Ok(cg.ir().atomicrmw(
        AtomicRMWBinOp::Add,
        strong,
        one,
        AtomicOrdering::Monotonic,
        labels::LL_REFCOUNT_INC,
    )?)
}

/// Plain `load` + `add` + `store` — sound only for
/// [`RefcountAtomicity::Plain`] (a class proven to never cross a `spawn`).
fn emit_inc_plain<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strong: PointerValue<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    let cur = expect_int(
        cg.ir().load(i32_ty, strong, labels::LL_REFCOUNT_INC)?,
        "shared strong count is i32",
    )?;
    let next = cg.ir().int_add(cur, one, labels::LL_REFCOUNT_INC)?;
    cg.ir().store(strong, next)?;
    Ok(cur)
}

/// `atomicrmw sub … release` — the cross-thread-safe decrement, a
/// faithful transcription of the runtime `axle_refcount_decrement`.
/// `Release` publishes any writes prior to the drop; the matching
/// `Acquire` fence is emitted by the caller on the last-drop edge.
fn emit_dec_atomic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strong: PointerValue<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    Ok(cg.ir().atomicrmw(
        AtomicRMWBinOp::Sub,
        strong,
        one,
        AtomicOrdering::Release,
        labels::LL_REFCOUNT_DEC,
    )?)
}

/// Plain `load` + `sub` + `store` — sound only for
/// [`RefcountAtomicity::Plain`].
fn emit_dec_plain<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strong: PointerValue<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    let cur = expect_int(
        cg.ir().load(i32_ty, strong, labels::LL_REFCOUNT_DEC)?,
        "shared strong count is i32",
    )?;
    let next = cg.ir().int_sub(cur, one, labels::LL_REFCOUNT_DEC)?;
    cg.ir().store(strong, next)?;
    Ok(cur)
}

/// `RefcountInc { inner, atomicity, .. }` — bump the strong count inline,
/// then return the pointer unchanged.
pub(in crate::hir_codegen) fn refcount_inc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    atomicity: RefcountAtomicity,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    // A `Borrows` parameter is proven non-retaining + caller-dominated by
    // `hir_passes::param_rc_convention`, so its co-ownership inc is net-zero.
    // Read the stamped convention off the parameter and skip the count bump,
    // returning the pointer unchanged — the codegen half of the elision
    // `refcount_balance` already applies to a `Borrows`-param store source
    // (sema decides, codegen reads).
    if let HirExprKind::Param(pid) = &inner.kind {
        if cg
            .current_param(*pid)
            .is_some_and(|p| p.rc_convention == ParamRcConvention::Borrows)
        {
            return Ok(val);
        }
    }
    let ptr = val.expect_pointer("refcount_inc")?;
    let nullability = PointerNullability::of(&inner.ty);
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
    let i32_ty = cg.context.i32_type();
    let cont_bb = match nullability {
        PointerNullability::MaybeNull => {
            let parent_fn = cg.current_function()?;
            let do_bb = cg.ir().append_in(parent_fn, labels::LL_REFCOUNT_INC_DO_BB);
            let cont_bb = cg
                .ir()
                .append_in(parent_fn, labels::LL_REFCOUNT_INC_CONT_BB);
            let is_null = cg.ir().is_null(ptr, labels::LL_REFCOUNT_INC_NULL_CMP)?;
            cg.ir().cond_br(is_null, cont_bb, do_bb)?;
            cg.ir().position(do_bb);
            Some(cont_bb)
        }
        PointerNullability::ProvenNonNull => None,
    };

    let strong = shared_strong_field(cg, ptr, labels::LL_REFCOUNT_STRONG_GEP)?;
    let one = i32_ty.const_int(1, false);
    let prev = match atomicity {
        RefcountAtomicity::Atomic => emit_inc_atomic(cg, strong, one)?,
        RefcountAtomicity::Plain => emit_inc_plain(cg, strong, one)?,
    };
    // Overflow-abort, mirroring the runtime and `Arc::clone`: a wrap of the
    // strong count from `u32::MAX` to 0 would let the next decrement free
    // still-live data. Unreachable in practice (the live handles would
    // exhaust memory long first), so this is a cold branch never taken.
    let max = i32_ty.const_int(u32::MAX as u64, false);
    let ovf = cg
        .ir()
        .int_compare(IntPredicate::EQ, prev, max, labels::LL_REFCOUNT_INC_OVF_CMP)?;
    emit_runtime_guard(
        cg,
        ovf,
        labels::LL_REFCOUNT_INC_OVF_PANIC,
        labels::LL_REFCOUNT_INC_OVF_OK,
        labels::LL_REFCOUNT_INC_OVF_ABORT,
        REFCOUNT_INC_OVERFLOW_MSG,
    )?;
    if let Some(cont_bb) = cont_bb {
        cg.ir().br(cont_bb)?;
        cg.ir().position(cont_bb);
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
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    // A `Borrows` parameter is proven non-retaining, so it never received a
    // co-ownership inc — its matching dec is net-zero and elided, pairing
    // with the `refcount_balance` skip. Read the stamped convention and
    // return the pointer without touching the count / drop diamond.
    if let HirExprKind::Param(pid) = &inner.kind {
        if cg
            .current_param(*pid)
            .is_some_and(|p| p.rc_convention == ParamRcConvention::Borrows)
        {
            return Ok(val);
        }
    }
    let ptr = val.expect_pointer("refcount_dec")?;
    let nullability = PointerNullability::of(&inner.ty);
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
) -> Result<IntValue<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    let bool_ty = cg.context.bool_type();

    let null_edge = match nullability {
        PointerNullability::MaybeNull => {
            let parent_fn = cg.current_function()?;
            let do_bb = cg.ir().append_in(parent_fn, labels::LL_REFCOUNT_DEC_DO_BB);
            let null_bb = cg
                .ir()
                .append_in(parent_fn, labels::LL_REFCOUNT_DEC_NULL_BB);
            let cont_bb = cg
                .ir()
                .append_in(parent_fn, labels::LL_REFCOUNT_DEC_CONT_BB);
            let is_null = cg.ir().is_null(ptr, labels::LL_REFCOUNT_DEC_NULL_CMP)?;
            cg.ir().cond_br(is_null, null_bb, do_bb)?;
            cg.ir().position(do_bb);
            Some((null_bb, cont_bb))
        }
        PointerNullability::ProvenNonNull => None,
    };

    let strong = shared_strong_field(cg, ptr, labels::LL_REFCOUNT_STRONG_GEP)?;
    let one = i32_ty.const_int(1, false);
    let prev = match atomicity {
        RefcountAtomicity::Atomic => emit_dec_atomic(cg, strong, one)?,
        RefcountAtomicity::Plain => emit_dec_plain(cg, strong, one)?,
    };
    // Underflow-abort, mirroring the runtime: a decrement past zero would
    // wrap the count to `u32::MAX`, revive freed data and report "not last"
    // so the destructor never runs. In correct codegen the count is always
    // ≥ 1 here (`refcount_balance` pairs every dec with an inc), so this is a
    // cold defence against a compiler-side balance bug, never user-reachable.
    let zero = i32_ty.const_zero();
    let uf = cg
        .ir()
        .int_compare(IntPredicate::EQ, prev, zero, labels::LL_REFCOUNT_DEC_UF_CMP)?;
    emit_runtime_guard(
        cg,
        uf,
        labels::LL_REFCOUNT_DEC_UF_PANIC,
        labels::LL_REFCOUNT_DEC_UF_OK,
        labels::LL_REFCOUNT_DEC_UF_ABORT,
        REFCOUNT_DEC_UNDERFLOW_MSG,
    )?;
    let sentinel = i32_ty.const_int(REFCOUNT_LAST_DROP, false);
    let is_last_do = cg.ir().int_compare(
        IntPredicate::EQ,
        prev,
        sentinel,
        labels::LL_REFCOUNT_IS_ZERO,
    )?;

    let Some((null_bb, cont_bb)) = null_edge else {
        // Proven non-null: there is no null edge to merge into a φ — the
        // do-path comparison is the whole answer.
        return Ok(is_last_do);
    };

    // The underflow guard split the do-path, so the φ predecessor is the
    // block the builder now sits in (the guard's ok continuation), not `do_bb`.
    let do_exit = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_NO_INSERT_BLOCK))?;
    cg.ir().br(cont_bb)?;

    cg.ir().position(null_bb);
    cg.ir().br(cont_bb)?;

    cg.ir().position(cont_bb);
    let is_last = expect_int(
        cg.ir().phi(
            bool_ty.as_basic_type_enum(),
            &[
                (is_last_do.into(), do_exit),
                (bool_ty.const_zero().into(), null_bb),
            ],
            labels::LL_REFCOUNT_IS_LAST_PHI,
        )?,
        "refcount dec last-drop predicate is i1",
    )?;
    Ok(is_last)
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
    let free_sym = cg.abi().resolve_runtime(fn_name::SHARED_FREE)?;

    let parent_fn = cg
        .ir()
        .insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_NO_INSERT_BLOCK))?;
    let drop_bb = cg.ir().append_in(parent_fn, labels::LL_REFCOUNT_DROP_BB);
    let end_bb = cg.ir().append_in(parent_fn, labels::LL_REFCOUNT_END_BB);
    let drop_br = cg.ir().cond_br(is_last, drop_bb, end_bb)?;
    // Tag `drop_bb` (the last-strong edge, `is_last == true`) as the cold
    // arm: for aliased `shared<T>` a decrement is usually *not* the last
    // reference, so the destructor + `axle_shared_free` sequence stays off
    // the hot dec path. The `RuntimeErrorGuard` profile `(1, 1000)` puts
    // the weight on the false (continue) edge — the same cold-when-true
    // shape the inc/dec overflow guards in this file already carry.
    branch_weights::attach(cg.context, drop_br, BranchProfile::RuntimeErrorGuard);

    cg.ir().position(drop_bb);
    // Acquire fence on the last-drop edge, mirroring the runtime's
    // `fence(Acquire)`: it synchronises with every prior release-decrement
    // (this dec used `Release`) so the destructor below reads the latest
    // payload bytes written by sibling threads that dropped their refs —
    // the `Arc::drop` discipline. It sits on this edge alone, so a non-last
    // decrement pays no barrier. `RefcountAtomicity::Plain` never had a
    // cross-thread writer to synchronise with, so the fence is skipped
    // entirely on that path. A fence is void-typed, so it carries no SSA name.
    if atomicity == RefcountAtomicity::Atomic {
        cg.ir().fence(AtomicOrdering::Acquire, false, "")?;
    }
    // Run the class destructor before releasing the storage —
    // `axle_shared_free` frees the block but never invokes the user dtor,
    // so without this an owning element's RAII resources leak on the last
    // drop.
    if let Some(class_id) = class_id {
        if let Some(&dtor_fid) = cg.indices.destructors.get(&class_id) {
            let dtor_fn = cg.resolve_function(dtor_fid)?;
            cg.ir()
                .call(dtor_fn, &[ptr.into()], labels::LL_REFCOUNT_DTOR_CALL)?;
        }
    }
    RuntimeCall::new(cg, &free_sym, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_FREE_CALL)?;
    cg.ir().br(end_bb)?;

    cg.ir().position(end_bb);
    Ok(())
}
