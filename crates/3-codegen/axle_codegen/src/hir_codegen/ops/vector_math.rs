//! A math method the runtime also carries over whole vectors, called so the
//! loop vectoriser can widen it.
//!
//! Sema stamps [`VectorMath`] on the call a primitive method resolves to
//! (`x.sin()` on an `f32`). That call names a stdlib function whose body
//! forwards to the libm routine. Here the call goes to the routine itself,
//! carrying the list of the runtime's kernels: a loop the vectoriser widens
//! then calls one kernel per vector instead of the scalar routine once per
//! lane.
//!
//! Offered only from a function in [`FpMode::Fast`]: a kernel rounds within a
//! few units in the last place of the scalar routine, so a loop computes its
//! vector iterations and its scalar remainder differently, which is a result
//! the function has to have allowed. Offered only where the compiler folds the
//! kernels into the module ([`VectorKernels::Folded`]). Anywhere else the call
//! is the ordinary one to the stdlib function.

use axle_hir::{CallEffect, FpMode, VectorLane, VectorMath};

use axle_codegen_llvm_kernel::annotate::{
    self, Access, AttrKind, FnAttrPlan, MemoryEffectSpec, VectorVariant,
};
use axle_codegen_llvm_kernel::calls::FnParams;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Function, Value};
use axle_codegen_llvm_kernel::module;
use axle_codegen_llvm_kernel::types::FloatBits;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::args;
use crate::hir_codegen::expr::calls::CallOperands;
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::{ProgramCodegen, VectorKernels};
use crate::labels::LL_CALL;

/// The routine sema stamped on a call, when the function being emitted may be
/// offered its kernels.
pub(in crate::hir_codegen) fn offered(
    cg: &ProgramCodegen<'_, '_>,
    effect: &CallEffect,
) -> Option<VectorMath> {
    let allowed =
        cg.current_fp_mode() == FpMode::Fast && cg.opts.vector_kernels == VectorKernels::Folded;
    effect.vector_math().filter(|_| allowed)
}

/// Emit the call to `routine` on `operands`, naming its kernels.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    routine: VectorMath,
    operands: CallOperands<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let scalar = declare_routine(cg, routine)?;
    let lowered = args::lower_args(cg, operands.args, args::ArgProofs::Stamped(operands.effect))?;
    let site = cg.ir().call(scalar, &lowered, LL_CALL)?;
    if let Some(call) = site.instruction() {
        fast_math::apply_to_instruction(call, cg.current_fp_mode());
    }
    let widest = cg.opts.simd.max_lane_bits();
    let kernels: Vec<(u32, String)> = routine
        .lane_counts()
        .iter()
        .filter(|lanes| **lanes * routine.lane_bits() <= widest)
        .map(|lanes| (*lanes, routine.kernel_symbol(*lanes)))
        .collect();
    let variants: Vec<VectorVariant<'_>> = kernels
        .iter()
        .map(|(lanes, symbol)| VectorVariant {
            lanes: *lanes,
            routine: symbol,
        })
        .collect();
    annotate::name_vector_variants(&cg.mcg.module, site, &variants)?;
    downcast::call_site_basic(site).ok_or_else(|| internal_err(msg::VECTOR_MATH_YIELDS_NO_VALUE))
}

/// The libm routine's declaration, with the summary its only effect earns:
/// it writes `errno` and nothing else, and nothing Axle compiles reads that.
/// A call the optimiser believed could write memory would not be widened.
/// The claim under-states libm on purpose and is reached only under
/// `@float(fast)`, where [`offered`] admits the routine: a strict function
/// keeps the scalar call and its `errno`.
fn declare_routine<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    routine: VectorMath,
) -> Result<Function<'ctx>, CodegenError> {
    let types = cg.context.types();
    let lane = match routine.lane() {
        VectorLane::F32 => types.float(FloatBits::B32),
    };
    let signature = FnParams::new().and(lane).fn_type(lane);
    let scalar = module::get_or_declare_fn(&cg.mcg.module, routine.scalar_symbol(), signature)?;
    let summary = FnAttrPlan {
        fn_attrs: vec![AttrKind::Nounwind, AttrKind::Willreturn, AttrKind::Nofree],
        memory: Some(MemoryEffectSpec {
            argmem: Access::None,
            inaccessible: Access::None,
            errno: Access::None,
            other: Access::None,
        }),
        ..Default::default()
    };
    annotate::apply_fn_plan(types, scalar, &summary)?;
    Ok(scalar)
}
