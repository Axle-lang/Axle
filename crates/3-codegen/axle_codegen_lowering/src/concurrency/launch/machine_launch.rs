//! The launch of a `spawn` that runs without a stack: the machine's own frame
//! and `axle_coro_launch`, with no thunk between them.
//!
//! A launch with a stack hands its arguments to a thunk, which releases what
//! was given away once the target returned. Here nothing runs after the
//! machine, so the runtime calls the launch's reclaim ([`super::refused_launch`])
//! when the machine is over, on a block packed only when some argument is owed
//! a release.
//!
//! Entry: a `spawn` stamped `SpawnRuntime::Coroutine` and its resolved target.
//! Exit: the arguments of its door, in order.

use axle_hir::expr::HirSpawn;

use axle_codegen_llvm_kernel::ir::{Pointer, Value};

use super::args_block::ArgsBlock;
use super::args_plan::{ArgsShape, SpawnArgsPlan};
use super::refused_launch;
use super::spawn::{SpawnKind, SpawnTarget};
use crate::concurrency::frame::coro_create::BuiltCoroFrame;
use crate::concurrency::frame::result_release::ReleaseWords;
use crate::error::{internal_err, msg, CodegenError};
use crate::ProgramCodegen;

/// What `axle_coro_launch` takes for the machine `target` names: its frame, the
/// release of a value nobody consumes, and what was given away beside them.
pub(super) fn door_args<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    spawn: &HirSpawn,
    target: SpawnTarget<'_, 'ctx>,
    values: &[Value<'ctx>],
) -> Result<Vec<Value<'ctx>>, CodegenError> {
    let SpawnKind::Machine(site) = target.kind else {
        return Err(internal_err(msg::SPAWN_WITHOUT_A_STACK_NEEDS_A_MACHINE));
    };
    let handed = HandedBlock::of(cg, &target.args, values)?;

    // The values past the target's arguments are the roots handed beside them,
    // which the machine never reads.
    let machine_args = values
        .get(..target.args.arg_exprs.len())
        .ok_or_else(|| internal_err(msg::SPAWN_THUNK_ARGS_SHORTER_THAN_TARGET))?;
    let frame = BuiltCoroFrame::build(cg, site, machine_args)?;
    let unclaimed = ReleaseWords::of(cg, spawn.result.unclaimed())?;
    Ok(vec![
        frame.resume.into(),
        frame.base.into(),
        frame.size.into(),
        frame.drops.into(),
        frame.drop_count.into(),
        unclaimed.kind.into(),
        unclaimed.destructor.into(),
        handed.block.into(),
        handed.reclaim.into(),
    ])
}

/// What the launch gives away beside the frame: both null when nothing is.
struct HandedBlock<'ctx> {
    block: Pointer<'ctx>,
    reclaim: Pointer<'ctx>,
}

impl<'ctx> HandedBlock<'ctx> {
    fn of(
        cg: &mut ProgramCodegen<'ctx, '_>,
        args: &SpawnArgsPlan<'_, 'ctx>,
        slots: &[Value<'ctx>],
    ) -> Result<Self, CodegenError> {
        if !ArgsShape::of(args).owes_a_release() {
            let null = cg.pointer_type().const_null();
            return Ok(Self {
                block: null,
                reclaim: null,
            });
        }
        let block = ArgsBlock::packed(cg, &args.arg_llvm_tys, slots)?;
        let reclaim = refused_launch::reclaim_address(cg, args, block)?;
        Ok(Self {
            block: block.ptr,
            reclaim,
        })
    }
}
