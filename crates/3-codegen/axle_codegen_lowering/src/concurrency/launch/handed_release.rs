//! The one body that releases what a launch handed over.
//!
//! Two callers owe the same releases over the same arguments: the worker thunk
//! once its target has returned, and the reclaim of a launch the runtime
//! refused ([`super::refused_launch`]). Emitted twice, the element walks and
//! destructor calls of a transferred value would sit in the module twice and
//! could drift apart. So they are one internal `void (args…)` function per
//! argument shape, which both call with the values they unpacked.
//!
//! It is kept out of line: inlined into the thunk it would be duplicated again,
//! for the reclaim's copy, and the call it costs comes once per task, beside
//! the runtime calls a task's end already makes.
//!
//! A shape that owes nothing — every argument lent or abandoned — has no
//! function, and its callers emit nothing.
//!
//! Entry: the arguments' values, in the order the block lays them out. Exit:
//! every co-owned reference is dropped and every transferred value released,
//! once.

use axle_common::abi::symbol;

use axle_codegen_llvm_kernel::annotate::{self, AttrKind, FnAttrPlan};
use axle_codegen_llvm_kernel::calls::{self, CallArgs, FnParams};
use axle_codegen_llvm_kernel::ir::{Function, Value};
use axle_codegen_llvm_kernel::regions::{SynthFn, SynthFnPlan};

use super::args_plan::{ArgsShape, SpawnArgsPlan};
use super::handover;
use crate::error::CodegenError;
use crate::labels;
use crate::ProgramCodegen;

/// Release what `args` handed over, given the `values` the caller unpacked from
/// the block. Emits nothing for a shape that owes nothing.
pub(super) fn release<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &SpawnArgsPlan<'_, 'ctx>,
    values: &[Value<'ctx>],
) -> Result<(), CodegenError> {
    let shape = ArgsShape::of(args);
    if !shape.owes_a_release() {
        return Ok(());
    }
    let function = cg.shared_function(
        |module| &mut module.handed_releases,
        shape,
        |cg| emit(cg, args),
    )?;
    let mut call_args = CallArgs::with_capacity(values.len());
    call_args.extend(values.iter().copied());
    cg.ir()
        .call(function, &call_args, labels::LL_HANDED_RELEASE_CALL)?;
    Ok(())
}

/// `void release(args…)`: one parameter per argument, in block order.
fn emit<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &SpawnArgsPlan<'_, 'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let index = cg.mcg.handed_releases.next_number();
    let name = symbol::spawn_release_name(index);

    let mut params = FnParams::with_capacity(args.arg_llvm_tys.len());
    for repr in &args.arg_llvm_tys {
        params.push(*repr);
    }
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: &name,
            signature: params.fn_type_void(cg.types()),
            entry: labels::LL_ENTRY_BB,
        },
    )?;
    let function = synth.function();
    annotate::apply_fn_plan(
        cg.types(),
        function,
        &FnAttrPlan {
            fn_attrs: vec![AttrKind::Noinline],
            ..Default::default()
        },
    )?;

    let values = (0..args.arg_llvm_tys.len())
        .map(|index| calls::nth_param(function, index))
        .collect::<Result<Vec<_>, _>>()?;
    handover::release_handed(cg, &args.handed(&values))?;

    cg.ir().ret(None)?;
    Ok(synth.close(&cg.ir()))
}
