//! `RefcountInc` — the co-ownership bump, and the two guards around it.
//!
//! Entry: a `shared<T>` user pointer, or the `HirExpr` that names one. Exit:
//! the count is one higher on every path the operand was non-null on, and the
//! builder sits in a live block — the null guard and the overflow guard each
//! close their own region, so no caller inherits a dangling edge.
//!
//! The shape and the orderings are documented once, in the parent module.

use axle_common::abi::REFCOUNT_INC_OVERFLOW_MSG;
use axle_hir::{HirExpr, HirExprKind, PointerNullability, RefcountAtomicity};

use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::ir::{Pointer, Value};
use axle_codegen_kernel::regions::{NullGuard, NullGuardLabels};

use super::count::StrongCount;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::runtime_call::emit_runtime_guard;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// `RefcountInc { inner, atomicity, .. }` — bump the strong count inline,
/// then return the pointer unchanged.
///
/// **`inner` must be a pure place.** It is lowered here, at the bump, and the
/// statement sema spliced this node into may name the same operand again; a
/// stamp over a call or any other side-effecting operand would run the effect
/// twice and leave the count describing a different object than the program
/// does. Every writer of the node (`hir_passes::refcount_balance`,
/// `drop_insertion`) builds `inner` from a local, a parameter or a field read,
/// and nothing here can check that it did.
pub(in crate::hir_codegen) fn refcount_inc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
    inner: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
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
/// mirrors the runtime no-op on a null `Nullable<Shared<T>>`; `NonNull`
/// (an operand typed `HeapShared(T)`, never `Nullable`) skips the branch
/// entirely instead of relying on LLVM to fold it away.
///
/// # Errors
/// Propagates the GEP / atomicrmw / guard IR-assembly failures.
pub(in crate::hir_codegen) fn emit_refcount_inc_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    atomicity: RefcountAtomicity,
    ptr: Pointer<'ctx>,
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

    let count = StrongCount::of(cg, ptr)?;
    let prev = count.increment(cg, atomicity)?;
    // Overflow-abort, mirroring the runtime and `Arc::clone`: a wrap of the
    // strong count from `u32::MAX` to 0 would let the next decrement free
    // still-live data. Unreachable in practice (the live handles would
    // exhaust memory long first), so this is a cold branch never taken.
    let max = cg.ir().const_exact(count.repr, i128::from(u32::MAX))?;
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
