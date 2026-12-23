//! What a refused launch gives back to the frame that asked for it.
//!
//! A launch hands the worker two things before the runtime is called: the
//! references and values each argument's `ArgHandover` names, and the argument
//! block. The worker releases both — the block as soon as it has unpacked it,
//! the arguments once the target returns. A door that refuses answers no handle
//! and runs no worker, so nothing would ever release either: every co-owned
//! `Shared<T>` keeps the count the frame raised for a task that does not exist,
//! every transferred value has no owner left, and the block is lost.
//!
//! The runtime cannot give them back by itself: only codegen knows the block's
//! size and what each field owes. So every launch door is handed a **reclaim
//! function** beside the thunk — the worker thunk with its target taken out:
//! unpack the block, free it, release what was handed through the body the
//! thunk itself calls ([`super::handed_release`]). The door calls it on the
//! path where it refuses, and a prepared thread carries it until its `run()`.
//!
//! Passed to the door rather than called from the launching frame, so a launch
//! that succeeds — every launch but one a platform out of stacks or threads
//! refuses — runs no test and no branch for it. It is a function of the
//! argument block's shape alone, so every launch of that shape shares one
//! ([`ProgramCodegen::shared_function`]), and it is `cold`.
//!
//! Entry: the arguments a launch is about to pack. Exit: the address the door
//! takes as its reclaim, null for a launch that packs nothing.

use axle_common::abi::symbol;

use axle_codegen_llvm_kernel::annotate::{self, AttrKind, FnAttrPlan};
use axle_codegen_llvm_kernel::calls::{self, FnParams};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Function, Int, Pointer};
use axle_codegen_llvm_kernel::regions::{SynthFn, SynthFnPlan};

use super::args_block::ArgsBlock;
use super::args_plan::{ArgsShape, SpawnArgsPlan};
use super::handed_release;
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::ProgramCodegen;

/// The address a launch door takes as the reclaim of `block`: the function
/// giving back a block of `args`' shape, or null when the launch packs no
/// argument and so hands nothing over.
pub(super) fn reclaim_address<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &SpawnArgsPlan<'_, 'ctx>,
    block: ArgsBlock<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    if args.arg_llvm_tys.is_empty() {
        return Ok(cg.pointer_type().const_null());
    }
    let reclaim = cg.shared_function(
        |module| &mut module.launch_reclaims,
        ArgsShape::of(args),
        |cg| emit(cg, args, block.size),
    )?;
    Ok(reclaim.address())
}

/// `void reclaim(ptr block)`: the worker thunk's own handling of the
/// arguments, with no target between the unpack and the release.
fn emit<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &SpawnArgsPlan<'_, 'ctx>,
    block_size: Int<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let index = cg.mcg.launch_reclaims.next_number();
    let name = symbol::spawn_reclaim_name(index);
    let signature = FnParams::new()
        .and(cg.pointer_type())
        .fn_type_void(cg.types());
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: &name,
            signature,
            entry: labels::LL_ENTRY_BB,
        },
    )?;
    let function = synth.function();
    annotate::apply_fn_plan(
        cg.types(),
        function,
        &FnAttrPlan {
            fn_attrs: vec![AttrKind::Cold, AttrKind::Noinline],
            ..Default::default()
        },
    )?;
    let block = ArgsBlock {
        ptr: downcast::expect_ptr(
            calls::nth_param(function, 0)?,
            msg::THE_LAUNCH_RECLAIM_TAKES_THE_ARGUMENT_BLOCK,
        )?,
        size: block_size,
    };

    // The arguments are read out of the block only when one of them is
    // owed a release, and always before the block is freed.
    if ArgsShape::of(args).owes_a_release() {
        let unpacked = block.unpack(cg, &args.arg_llvm_tys)?;
        block.free_detached(cg)?;
        handed_release::release(cg, args, &unpacked)?;
    } else {
        block.free_detached(cg)?;
    }
    cg.ir().ret(None)?;
    Ok(synth.close(&cg.ir()))
}
