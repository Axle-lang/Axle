//! The two halves of a launch argument's handover, transcribed from the
//! `ArgHandover` stamp the escape pass writes on the `Spawn` node.
//!
//! Frame side, at the launch ([`raise_co_owned`]): a co-owned `Shared<T>` the
//! frame keeps its own reference to is raised once for the task, before the
//! argument block is published. Worker side, once the target returns
//! ([`release_handed`]): each co-owned reference is dropped and each
//! transferred value released — whether or not the target raised, since a
//! raise changes nothing about who owns the arguments.
//!
//! The counts are atomic whatever the class: a value crossing a launch is one
//! `thread_locality` seeds as escaping, so its plain spelling would race.
//!
//! Entry: the arguments' values, in the order the block lays them out. Exit:
//! the builder sits after the last raise or release.

use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{CountSource, HandedRelease, RefcountAtomicity};

use axle_hir::expr::ArgHandover;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::types::Repr;

use super::discard;
use crate::alloc::array_free::lower_free_array_ptr;
use crate::alloc::dtor;
use crate::alloc::refcount::{
    emit_refcount_dec_with_drop, emit_refcount_inc_ptr, PointerNullability,
};
use crate::alloc::trait_drop;
use crate::ctx::llvm_helpers::ExpectPointer;
use crate::error::{msg, CodegenError};
use crate::{labels, ProgramCodegen};

/// One argument as both halves see it: its handover, its value, and the two
/// shapes a release may need.
pub(in super::super) struct HandedArg<'a, 'ctx> {
    pub(in super::super) handover: &'a ArgHandover,
    pub(in super::super) value: Value<'ctx>,
    /// The argument's type — what sizes a transferred array's free.
    pub(in super::super) ty: &'a HirType,
    /// The argument's block field type — what a transferred struct is
    /// spilled as before its destructor runs.
    pub(in super::super) repr: Repr<'ctx>,
}

/// Raise the count of every co-owned argument the frame keeps a reference to.
///
/// A null handle is a no-op, like every other raise: a `Shared<T>?` argument
/// may carry one.
pub(super) fn raise_co_owned<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HandedArg<'_, 'ctx>],
) -> Result<(), CodegenError> {
    for arg in args {
        if let ArgHandover::CoOwned {
            count: CountSource::Raised,
            ..
        } = arg.handover
        {
            let ptr = arg.value.expect_pointer(msg::SPAWN_CO_OWNED_ARG)?;
            emit_refcount_inc_ptr(
                cg,
                RefcountAtomicity::Atomic,
                ptr,
                PointerNullability::MaybeNull,
            )?;
        }
    }
    Ok(())
}

/// Release, in the worker, every argument the task co-owns or was handed.
pub(super) fn release_handed<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HandedArg<'_, 'ctx>],
) -> Result<(), CodegenError> {
    for (index, arg) in args.iter().enumerate() {
        match arg.handover {
            ArgHandover::Lent | ArgHandover::Abandoned | ArgHandover::RootTransferred { .. } => {}
            ArgHandover::CoOwned { class, .. } => {
                let ptr = arg.value.expect_pointer(msg::SPAWN_CO_OWNED_ARG)?;
                emit_refcount_dec_with_drop(
                    cg,
                    ptr,
                    *class,
                    RefcountAtomicity::Atomic,
                    PointerNullability::MaybeNull,
                )?;
            }
            ArgHandover::Transferred(release) => {
                release_one(cg, &labels::ll_thunk_arg(index), arg, release)?
            }
        }
    }
    Ok(())
}

/// The release a transferred argument is owed — the one its launching frame
/// would have run at scope exit. A `Thread` entry's discarded result takes the
/// same one ([`super::discard`]), its `spill` slot its own: the result is not
/// an argument, and a shared name would read as one in a dump of the thunk.
pub(super) fn release_one<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    spill: &str,
    arg: &HandedArg<'_, 'ctx>,
    release: &HandedRelease,
) -> Result<(), CodegenError> {
    match release {
        HandedRelease::String => {
            discard::free_string(cg, arg.value.expect_pointer(msg::SPAWN_HANDED_STRING_ARG)?)
        }
        HandedRelease::Object(class) => discard::drop_owned(
            cg,
            *class,
            arg.value.expect_pointer(msg::SPAWN_HANDED_OBJECT_ARG)?,
        ),
        HandedRelease::Array(cleanup) => {
            let ptr = arg.value.expect_pointer(msg::SPAWN_HANDED_ARRAY_ARG)?;
            lower_free_array_ptr(cg, ptr, arg.ty, cleanup)
        }
        HandedRelease::Struct(id) => {
            // A destructor takes its receiver by address, and the worker holds
            // the struct as a value: spill it to a slot of this thunk's own frame.
            let slot = cg.ir().slot_in_entry(arg.repr, spill)?;
            cg.ir().store_at(slot, arg.value)?;
            dtor::emit_required(cg, *id, slot.ptr())
        }
        HandedRelease::Trait(trait_id) => trait_drop::release(
            cg,
            *trait_id,
            arg.value.expect_pointer(msg::SPAWN_HANDED_OBJECT_ARG)?,
            PointerNullability::NonNull,
        ),
        HandedRelease::Handle(teardown) => {
            // A handle is an `i64` registry index: its release is the class's
            // native `__release` call, not a free of the value. Emitted directly,
            // as `dtor::emit` does — the thunk holds no try-scope to route a
            // raise into.
            let teardown_fn = cg.resolve_function(*teardown)?;
            cg.ir().call(
                teardown_fn,
                &CallArgs::new().and(arg.value),
                labels::LL_THUNK_HANDLE_RELEASE_CALL,
            )?;
            Ok(())
        }
    }
}
