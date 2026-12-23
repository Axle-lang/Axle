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
//! Exit: the `i64` handle, polled for the refusal the launch may have raised.

use axle_hir::expr::HirSpawn;

use axle_codegen_llvm_kernel::ir::{Pointer, Value};

use super::args_block::ArgsBlock;
use super::args_plan::SpawnArgsPlan;
use super::coro_create::BuiltCoroFrame;
use super::handed_release::HandedShape;
use super::handover;
use super::refused_launch::LaunchReclaims;
use super::spawn::{SpawnKind, SpawnTarget};
use super::spawn_door::{self, SpawnDoor};
use crate::error::{internal_err, msg, CodegenError};
use crate::exceptions::emit_polled_unwind_check;
use crate::runtime::call_builder::RuntimeCall;
use crate::ProgramCodegen;

/// Launch the machine `target` names through `door`.
///
/// The arguments are evaluated before the frame is allocated, for the reason
/// [`super::coro_create::coro_create`] gives.
pub(super) fn launch<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    spawn: &HirSpawn,
    target: SpawnTarget<'_, 'ctx>,
    door: SpawnDoor,
) -> Result<Value<'ctx>, CodegenError> {
    let site = match target.kind {
        SpawnKind::MachineOnAStack(site) => site,
        SpawnKind::Function(_) | SpawnKind::Constructor(_) => {
            return Err(internal_err(msg::SPAWN_WITHOUT_A_STACK_NEEDS_A_MACHINE));
        }
    };
    let args = target.args;
    let slots = args.evaluate(cg)?;
    handover::raise_co_owned(cg, &args.handed(&slots))?;
    let handed = HandedBlock::of(cg, &args, &slots)?;

    // The slots past the target's arguments are the roots handed beside them,
    // which the machine never reads.
    let machine_args: Vec<Value<'ctx>> = slots.iter().copied().take(args.arg_exprs.len()).collect();
    let frame = BuiltCoroFrame::build(cg, site, &machine_args)?;

    let (result_kind, result_dtor) =
        spawn_door::unclaimed_release_args(cg, spawn.unclaimed_release)?;
    let handle = RuntimeCall::new(cg, door.symbol)
        .arg(frame.resume)
        .arg(frame.base)
        .arg(frame.size)
        .arg(frame.drops)
        .arg(frame.drop_count)
        .arg(result_kind)
        .arg(result_dtor)
        .arg(handed.block)
        .arg(handed.reclaim)
        .build_basic(door.label)?;
    emit_polled_unwind_check(cg, spawn.unwind.replay())?;
    Ok(handle)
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
        if !HandedShape::of(args).owes_a_release() {
            let null = cg.pointer_type().const_null();
            return Ok(Self {
                block: null,
                reclaim: null,
            });
        }
        let block = ArgsBlock::packed(cg, &args.arg_llvm_tys, slots)?;
        let reclaim = LaunchReclaims::address_for(cg, args, block)?;
        Ok(Self {
            block: block.ptr,
            reclaim,
        })
    }
}
