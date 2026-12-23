//! `spawn new Class(args)` on the worker: the object is allocated, tagged and
//! constructed inside the thunk.
//!
//! Entry: the builder sits in the thunk with the arguments unpacked. Exit: the
//! constructed object, or a freed one on the raised edge when the site's unwind
//! edge releases it.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::AbandonedBlockRelease;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{Function, Pointer, Value};
use axle_codegen_llvm_kernel::regions::{CondGuard, CondGuardLabels, GuardedEdge};
use axle_codegen_llvm_kernel::types::StructRepr;

use crate::alloc::array_free::{emit_dtor_then_free, FreeDoor};
use crate::error::{internal_err, msg, CodegenError};
use crate::exceptions::post_call_check;
use crate::labels;
use crate::ProgramCodegen;

/// The pieces of a `spawn new Class(args)` the thunk allocates and constructs
/// with.
pub(super) struct ConstructorLaunch<'ctx> {
    pub(super) ctor: Function<'ctx>,
    /// Read for `may_throw`, which decides whether the thunk polls after the
    /// constructor.
    pub(super) ctor_fid: FunctionId,
    pub(super) struct_ty: StructRepr<'ctx>,
    /// Stamped as the RTTI tag without re-resolving it from the constructor.
    pub(super) class_id: TypeId,
    /// What the raised edge releases of the object, from the site's own unwind
    /// edge (`hir_analyses::abandoned_release`).
    pub(super) abandoned: AbandonedBlockRelease,
}

impl<'ctx> ConstructorLaunch<'ctx> {
    /// The `malloc + zero + tag + ctor(self, args…)` sequence of a spawned
    /// `new`; returns `self` for the caller to widen into the handle.
    ///
    /// A constructor that raises leaves its object reachable from nothing: the
    /// pointer encodes as a plain word, so the consumer's exception poll drops
    /// the handle unread. The object is freed on the raised edge, where the
    /// handle is dead, and nowhere else — and only when the site's unwind edge
    /// carries [`AbandonedBlockRelease::HeapFree`] (`hir_analyses::abandoned_release`,
    /// the verdict the plain `new` path reads): a constructor that parked `self`
    /// leaves the block to leak rather than dangle. A `Discarded` result
    /// already selects null on that edge ([`super::discard::release_discarded`]),
    /// so the two releases never free one object twice.
    pub(super) fn emit<'hir>(
        &self,
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        unpacked_args: &[Value<'ctx>],
    ) -> Result<Pointer<'ctx>, CodegenError> {
        let self_ptr = cg.emit_struct_malloc(self.struct_ty)?;
        cg.ir().store(self_ptr, self.struct_ty.const_zero())?;
        // The tag precedes the constructor so `self is T` and trait dispatch
        // inside it read the real class. Unlike the guarded `new` path, a miss
        // here is sema/codegen drift, not an expected case.
        if cg.class_def(self.class_id).is_none() {
            return Err(internal_err(msg::SPAWN_CTOR_CLASS_LOOKUP_MISS));
        }
        cg.stamp_tag(self.struct_ty, self_ptr, self.class_id)?;
        let mut call_args = CallArgs::with_capacity(unpacked_args.len() + 1);
        call_args.push(self_ptr);
        call_args.extend(unpacked_args.iter().copied());
        cg.ir().call(self.ctor, &call_args, labels::LL_CTOR_CALL)?;
        if cg.callee_may_throw(self.ctor_fid) {
            match self.abandoned {
                AbandonedBlockRelease::HeapFree => free_if_raised(cg, self_ptr)?,
                AbandonedBlockRelease::Withheld => {}
                AbandonedBlockRelease::SharedRelease => {
                    return Err(internal_err(msg::SPAWN_CTOR_SHARED_BLOCK_RELEASE));
                }
            }
        }
        Ok(self_ptr)
    }
}

/// Free `object` when the exception flag is armed. No destructor runs: the
/// constructor did not finish, as on the `new` path.
///
/// A one-armed guard, not a branch with a phi: nothing is selected, `object`
/// flows on unchanged along both edges.
fn free_if_raised<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    object: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let raised = post_call_check::poll_raised(cg)?;
    let guard = CondGuard::open(
        &cg.ir(),
        raised,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_THUNK_CTOR_FAILED_BB,
            join: labels::LL_THUNK_CTOR_FAILED_END_BB,
        },
    )?;
    emit_dtor_then_free(cg, None, object, FreeDoor::Detached)?;
    guard.close(&cg.ir())?;
    Ok(())
}
