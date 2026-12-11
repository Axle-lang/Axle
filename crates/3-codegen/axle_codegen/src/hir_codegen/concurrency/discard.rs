//! The in-place release of a launched call's value that no consumer narrows.
//!
//! A `Thread`'s `join()` yields `void`, so an owned value widened into its
//! handle slot would never be freed. Sema stamps the release the value is owed
//! (`SpawnResult::Discarded`); this module transcribes it in the thunk, right
//! after the target returns. A `String`, a `Shared` reference or an owned
//! `Object` is released with the primitives an owned teardown uses. The
//! shapes those cannot name — an `Array` (`T[]`), a `Struct` with a destructor,
//! a stdlib `Handle` — are released by the code a transferred value of that
//! shape gets ([`super::handover::release_one`]); a handle's is a call to the
//! class's native `__release`, since its value is an `i64` registry index, not
//! storage.
//!
//! Entry: the builder sits in the thunk after the target, holding its raw
//! value. Exit: the value has been released once, or left alone when the
//! stamp names no release; the builder sits in the continuation.
//!
//! Calls are emitted directly, not through `RuntimeCall`: the arena cursor it
//! syncs belongs to the launching frame, not to the thunk. The exception poll
//! is shared with the post-call check and does go through the door, which syncs
//! nothing around it because its row writes nothing.

use axle_common::abi::symbol;
use axle_common::IntBits;
use axle_hir::{ArgHandover, AsyncDropKind, TypeId};

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::IntCmp;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Pointer};
use axle_codegen_llvm_kernel::regions::{
    CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels,
};

use super::handover::{self, HandedArg};
use super::thunk::ThunkValue;
use super::thunk_cache::WalkedRelease;
use crate::error::{msg, CodegenError};
use crate::hir_codegen::alloc::array_free::{emit_dtor_then_free, FreeDoor};
use crate::hir_codegen::alloc::dtor;
use crate::hir_codegen::exceptions::post_call_check;
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Release `value` through `release`, or through `walked` for a shape no kind
/// names, or emit nothing when neither is stamped or the target was `void`.
/// Sema stamps at most one; the kind wins if both ever arrive.
pub(super) fn release_discarded<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: ThunkValue<'ctx>,
    release: Option<AsyncDropKind>,
    walked: Option<&WalkedRelease>,
) -> Result<(), CodegenError> {
    match (release, walked) {
        (Some(release), _) => release_by_kind(cg, value, release),
        (None, Some(walked)) => release_walked(cg, value, walked),
        (None, None) => Ok(()),
    }
}

/// An `Array` buffer, a `Struct` with a destructor, or a `Handle`, released by
/// the same code a transferred argument of that shape gets.
///
/// Not selected to null on the raised path: a struct is a by-value aggregate
/// with no pointer to replace, and a raising target returned an undefined
/// one. The whole release sits behind the exception flag instead, which covers
/// the buffer too.
fn release_walked<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: ThunkValue<'ctx>,
    walked: &WalkedRelease,
) -> Result<(), CodegenError> {
    let ThunkValue::Native(Some(value)) = value else {
        return Ok(());
    };
    let repr = cg.mcg.type_mapper.map(&walked.ty)?;
    let raised = post_call_check::poll_raised(cg)?;
    let guard = CondGuard::open(
        &cg.ir(),
        raised,
        GuardedEdge::WhenFalse,
        CondGuardLabels {
            work: labels::LL_THUNK_RESULT_RELEASE_BB,
            join: labels::LL_THUNK_RESULT_RELEASE_END_BB,
        },
    )?;
    let kept = ArgHandover::Lent;
    let result = HandedArg {
        handover: &kept,
        value,
        ty: &walked.ty,
        repr,
    };
    handover::release_one(cg, labels::LL_THUNK_RESULT_SLOT, &result, &walked.release)?;
    guard.close(&cg.ir())?;
    Ok(())
}

/// Release `value` through `release`, or emit nothing when the target was
/// `void`.
///
/// A target that raised returned an undefined value, so the pointer is
/// replaced by null on that path, and every release below skips a null.
fn release_by_kind<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: ThunkValue<'ctx>,
    release: AsyncDropKind,
) -> Result<(), CodegenError> {
    let Some(ptr) = released_pointer(cg, value)? else {
        return Ok(());
    };
    let raised = post_call_check::poll_raised(cg)?;
    let null = cg.pointer_type().const_null();
    let ptr = cg
        .ir()
        .select(raised, null, ptr, labels::LL_THUNK_RESULT_OR_NULL)?;
    match release {
        AsyncDropKind::String => free_string(cg, ptr),
        AsyncDropKind::Owned(class) => drop_owned(cg, class, ptr),
        AsyncDropKind::Shared(class) => drop_shared(cg, class, ptr),
    }
}

/// The address a release frees: a native value is the pointer itself, and a
/// driven coroutine's widened result is that pointer carried as an integer —
/// every kind with a release is pointer-shaped, which the slot encodes as a
/// `ptrtoint`.
fn released_pointer<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: ThunkValue<'ctx>,
) -> Result<Option<Pointer<'ctx>>, CodegenError> {
    match value {
        ThunkValue::Native(None) => Ok(None),
        ThunkValue::Native(Some(value)) => Ok(Some(downcast::expect_ptr(
            value,
            msg::A_VALUE_WITH_A_RELEASE_IS_POINTER_SHAPED,
        )?)),
        ThunkValue::Widened(slot) => {
            let ptr_ty = cg.pointer_type();
            Ok(Some(cg.ir().int_to_ptr(
                slot,
                ptr_ty,
                labels::LL_THUNK_RESULT_ADDR,
            )?))
        }
    }
}

/// An owned `string`: `axle_string_free`, which skips a null and a literal.
/// Shared with the release of a handed launch argument ([`super::handover`]).
pub(super) fn free_string<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let free_fn = cg.declare_runtime(symbol::STRING_FREE)?;
    cg.ir().call(
        free_fn,
        &CallArgs::new().and(ptr),
        labels::LL_FFI_STR_FREE_CALL,
    )?;
    Ok(())
}

/// A single owned object: the dtor-then-free every owned teardown takes,
/// through its detached door — under a null guard, since neither the
/// destructor nor `free` tolerates one. Shared with the release of a handed
/// launch argument ([`super::handover`]).
pub(super) fn drop_owned<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: Option<TypeId>,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let guard = NullGuard::open(
        &cg.ir(),
        ptr,
        NullGuardLabels {
            compare: labels::LL_DROP_OWNED_IS_NULL,
            work: labels::LL_DROP_OWNED_DO_BB,
            join: labels::LL_DROP_OWNED_END_BB,
        },
    )?;
    emit_dtor_then_free(cg, class, ptr, FreeDoor::Detached)?;
    guard.close(&cg.ir())?;
    Ok(())
}

/// A `Shared<T>` strong reference: the runtime decrement, which skips a null,
/// orders the last drop and answers non-zero only for it; on that edge the
/// class destructor, then the shared block's release.
fn drop_shared<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: Option<TypeId>,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let dec_fn = cg.declare_runtime(symbol::REFCOUNT_DECREMENT)?;
    let site = cg
        .ir()
        .call(dec_fn, &CallArgs::new().and(ptr), labels::LL_REFCOUNT_DEC)?;
    let dropped_last = returned::of_call::<Int>(site, symbol::REFCOUNT_DECREMENT)?;
    let not_last = cg.types().int(IntBits::B32).const_zero();
    let is_last = cg.ir().int_compare(
        IntCmp::Ne,
        dropped_last,
        not_last,
        labels::LL_REFCOUNT_IS_ZERO,
    )?;
    let guard = CondGuard::open(
        &cg.ir(),
        is_last,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_REFCOUNT_DROP_BB,
            join: labels::LL_REFCOUNT_END_BB,
        },
    )?;
    if let Some(class) = class {
        dtor::emit_if_any(cg, class, ptr)?;
    }
    let free_fn = cg.declare_runtime(symbol::SHARED_FREE)?;
    cg.ir().call(
        free_fn,
        &CallArgs::new().and(ptr),
        labels::LL_REFCOUNT_FREE_CALL,
    )?;
    guard.close(&cg.ir())?;
    Ok(())
}

#[cfg(test)]
#[path = "discard_tests.rs"]
mod tests;
