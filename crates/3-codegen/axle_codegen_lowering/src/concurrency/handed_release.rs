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
use axle_hir_core::ty::HirType;

use axle_hir::expr::ArgHandover;

use axle_codegen_llvm_kernel::annotate::{self, AttrKind, FnAttrPlan};
use axle_codegen_llvm_kernel::calls::{self, CallArgs, FnParams};
use axle_codegen_llvm_kernel::ir::{Function, Value};
use axle_codegen_llvm_kernel::regions::{SynthFn, SynthFnPlan};
use axle_codegen_llvm_kernel::types::Repr;

use super::args_plan::SpawnArgsPlan;
use super::handover;
use crate::error::CodegenError;
use crate::labels;
use crate::ProgramCodegen;

/// Everything the release of a launch's arguments is a function of: the
/// block's layout, and what each argument is owed.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct HandedShape<'ctx> {
    /// The argument block's field types, in order.
    reprs: Vec<Repr<'ctx>>,
    /// Each argument's type — a transferred array's release reads its element
    /// type to size the free, which the block's field type does not say.
    tys: Vec<HirType>,
    /// Each argument's handover, in order.
    handover: Vec<ArgHandover>,
}

impl<'ctx> HandedShape<'ctx> {
    /// The shape of the arguments `args` packs. The parts are copied because
    /// the key outlives the launch site it was read from.
    pub(super) fn of(args: &SpawnArgsPlan<'_, 'ctx>) -> Self {
        Self {
            reprs: args.arg_llvm_tys.clone(),
            tys: args.slot_tys(),
            handover: args.slot_handovers(),
        }
    }

    /// Whether any argument is released by whoever takes the launch over.
    pub(super) fn owes_a_release(&self) -> bool {
        self.handover.iter().any(|handover| match handover {
            // A root-transferred argument is a borrow; the release is its
            // root slot's, which is a transfer of its own.
            ArgHandover::Lent | ArgHandover::Abandoned | ArgHandover::RootTransferred { .. } => {
                false
            }
            ArgHandover::CoOwned { .. } | ArgHandover::Transferred(_) => true,
        })
    }
}

/// The release functions a module has built, keyed by the argument shape each
/// one releases. A list searched linearly, as the spawn thunks' is: the key
/// holds types that are only comparable, and a module has few launch shapes.
#[derive(Default)]
pub(crate) struct HandedReleases<'ctx> {
    built: Vec<BuiltRelease<'ctx>>,
}

/// One emitted release function and the argument shape it releases.
struct BuiltRelease<'ctx> {
    shape: HandedShape<'ctx>,
    function: Function<'ctx>,
}

impl<'ctx> HandedReleases<'ctx> {
    /// Release what `args` handed over, given the `values` the caller unpacked
    /// from the block. Emits nothing for a shape that owes nothing.
    pub(super) fn release(
        cg: &mut ProgramCodegen<'ctx, '_>,
        args: &SpawnArgsPlan<'_, 'ctx>,
        values: &[Value<'ctx>],
    ) -> Result<(), CodegenError> {
        let shape = HandedShape::of(args);
        if !shape.owes_a_release() {
            return Ok(());
        }
        Self::release_owed(cg, args, shape, values)
    }

    /// [`Self::release`] for a `shape` its caller already knows owes one.
    pub(super) fn release_owed(
        cg: &mut ProgramCodegen<'ctx, '_>,
        args: &SpawnArgsPlan<'_, 'ctx>,
        shape: HandedShape<'ctx>,
        values: &[Value<'ctx>],
    ) -> Result<(), CodegenError> {
        let function = Self::function_for(cg, args, shape)?;

        let mut call_args = CallArgs::with_capacity(values.len());
        call_args.extend(values.iter().copied());
        cg.ir()
            .call(function, &call_args, labels::LL_HANDED_RELEASE_CALL)?;
        Ok(())
    }

    /// The function releasing arguments of `shape`, emitted on the first
    /// request.
    fn function_for(
        cg: &mut ProgramCodegen<'ctx, '_>,
        args: &SpawnArgsPlan<'_, 'ctx>,
        shape: HandedShape<'ctx>,
    ) -> Result<Function<'ctx>, CodegenError> {
        let known = cg
            .mcg
            .handed_releases
            .built
            .iter()
            .find(|built| built.shape == shape)
            .map(|built| built.function);
        if let Some(function) = known {
            return Ok(function);
        }
        let function = cg.emit_under_fresh_state(|cg| Self::emit(cg, args))?;
        cg.mcg
            .handed_releases
            .built
            .push(BuiltRelease { shape, function });
        Ok(function)
    }

    /// `void release(args…)`: one parameter per argument, in block order.
    fn emit(
        cg: &mut ProgramCodegen<'ctx, '_>,
        args: &SpawnArgsPlan<'_, 'ctx>,
    ) -> Result<Function<'ctx>, CodegenError> {
        let index = cg.mcg.handed_releases.built.len() + 1;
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
}
