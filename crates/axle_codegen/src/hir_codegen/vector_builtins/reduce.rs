//! Horizontal reductions: `Sum` / `Max` / `Min`.
//!
//! For each shape we either:
//! - call the multi-versioned runtime trampoline
//!   `__axle_simd_reduce_<op>_<elem>x<lanes>` when registered
//!   (currently the four float shapes f32x4/f32x8/f64x2/f64x4 for
//!   `sum`, plus `max`/`min` via baseline kernels), or
//! - emit the inline `llvm.vector.reduce.*` intrinsic, which LLVM
//!   legalises per the compile-time `target-features` baseline.

use super::{has_runtime_kernel, vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers;
use crate::hir_codegen::optimization::fast_math;
use crate::labels;
use axle_codegen_kernel::expect_vector;
use axle_common::abi::symbol;
use axle_hir::{HirExpr, VectorOp, VectorShape};
use inkwell::types::{BasicType, VectorType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, CallSiteValue, VectorValue};
use inkwell::AddressSpace;

/// Unwrap a reduction intrinsic/trampoline call to its scalar result and
/// stamp the function's fast-math flags on it — under `@fast` this is what
/// turns an ordered `llvm.vector.reduce.fadd` into a tree (pairwise)
/// reduction (`reassoc`). A no-op for the integer reductions (an integer
/// instruction doesn't accept FMF).
fn finish_reduce<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    site: CallSiteValue<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let basic = llvm_helpers::call_site_basic(site)
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))?;
    fast_math::apply_to_value(basic, cg.state.bindings.current_fp_mode);
    Ok(basic)
}

/// `v.sum()` — float lanes use `fadd` reduce (needs a `0.0` start
/// accumulator); integer lanes use `add` reduce (no start).
pub(super) fn lower_sum<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v = expect_vector(cg.lower_expr(&args[0])?, "vec sum: operand is a vector")?;
    let vec_ty = vec_llvm_ty(cg, shape)?;
    if has_runtime_kernel(shape) && shape.elem.is_float() {
        return emit_runtime_reduce(
            cg,
            &ReduceInputs {
                shape,
                vec_ty,
                op: VectorOp::Sum,
                v,
            },
        );
    }
    let elem_ll = vec_ty.get_element_type();
    let scalar_tag = shape.elem.bit_tag();
    if shape.elem.is_float() {
        let intrinsic_name = labels::ll_reduce_fadd_intrinsic(shape.lanes, scalar_tag);
        let fn_ty = elem_ll.fn_type(&[elem_ll.into(), vec_ty.into()], false);
        let func = cg
            .mcg
            .module
            .get_function(&intrinsic_name)
            .unwrap_or_else(|| cg.mcg.module.add_function(&intrinsic_name, fn_ty, None));
        let zero = elem_ll.into_float_type().const_zero();
        let args: [BasicMetadataValueEnum<'ctx>; 2] = [zero.into(), v.into()];
        let site = cg.ir().call(func, &args, labels::LL_VEC_REDUCE_FADD)?;
        finish_reduce(cg, site)
    } else {
        let intrinsic_name = labels::ll_reduce_iadd_intrinsic(shape.lanes, scalar_tag);
        let fn_ty = elem_ll.fn_type(&[vec_ty.into()], false);
        let func = cg
            .mcg
            .module
            .get_function(&intrinsic_name)
            .unwrap_or_else(|| cg.mcg.module.add_function(&intrinsic_name, fn_ty, None));
        let args: [BasicMetadataValueEnum<'ctx>; 1] = [v.into()];
        let site = cg.ir().call(func, &args, labels::LL_VEC_REDUCE_IADD)?;
        finish_reduce(cg, site)
    }
}

/// `v.max()` / `v.min()` — horizontal reduction to the lane scalar.
/// Float lanes: `llvm.vector.reduce.fmax/fmin.vNfM` (or runtime
/// trampoline for the four wired shapes). Signed integer lanes:
/// `llvm.vector.reduce.smax/smin.vNiM`; unsigned lanes (`u8x16`, …):
/// `umax/umin` — the lane signedness picks the opcode.
pub(super) fn lower_reduce_minmax<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    is_max: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v = expect_vector(
        cg.lower_expr(&args[0])?,
        "vec reduce min/max: operand is a vector",
    )?;
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let op = if is_max { VectorOp::Max } else { VectorOp::Min };
    if has_runtime_kernel(shape) && shape.elem.is_float() {
        return emit_runtime_reduce(
            cg,
            &ReduceInputs {
                shape,
                vec_ty,
                op,
                v,
            },
        );
    }
    let elem_ll = vec_ty.get_element_type();
    let scalar_tag = shape.elem.bit_tag();
    let (intrinsic_name, label) = if shape.elem.is_float() {
        if is_max {
            (
                labels::ll_reduce_fmax_intrinsic(shape.lanes, scalar_tag),
                labels::LL_VEC_REDUCE_FMAX,
            )
        } else {
            (
                labels::ll_reduce_fmin_intrinsic(shape.lanes, scalar_tag),
                labels::LL_VEC_REDUCE_FMIN,
            )
        }
    } else {
        // Integer lanes: the lane signedness picks `smax/smin` vs
        // `umax/umin`.
        let signed = shape.elem.is_signed();
        match (is_max, signed) {
            (true, true) => (
                labels::ll_reduce_smax_intrinsic(shape.lanes, scalar_tag),
                labels::LL_VEC_REDUCE_FMAX,
            ),
            (false, true) => (
                labels::ll_reduce_smin_intrinsic(shape.lanes, scalar_tag),
                labels::LL_VEC_REDUCE_FMIN,
            ),
            (true, false) => (
                labels::ll_reduce_umax_intrinsic(shape.lanes, scalar_tag),
                labels::LL_VEC_REDUCE_FMAX,
            ),
            (false, false) => (
                labels::ll_reduce_umin_intrinsic(shape.lanes, scalar_tag),
                labels::LL_VEC_REDUCE_FMIN,
            ),
        }
    };
    let fn_ty = elem_ll.fn_type(&[vec_ty.into()], false);
    let func = cg
        .mcg
        .module
        .get_function(&intrinsic_name)
        .unwrap_or_else(|| cg.mcg.module.add_function(&intrinsic_name, fn_ty, None));
    let metadata: [BasicMetadataValueEnum<'ctx>; 1] = [v.into()];
    let site = cg.ir().call(func, &metadata, label)?;
    finish_reduce(cg, site)
}

/// Reduce-op operand bundle — wraps the `(shape, llvm vector type,
/// op-discriminant, input SSA value)` quadruple that
/// `emit_runtime_reduce` consumes. Kills a 5-positional-arg signature.
struct ReduceInputs<'ctx> {
    shape: VectorShape,
    vec_ty: VectorType<'ctx>,
    op: VectorOp,
    v: VectorValue<'ctx>,
}

/// Emit a call to `__axle_simd_reduce_<op>_<elem>x<lanes>(in*, out*)`.
/// Spills the input vector to an alloca, allocates a scalar slot for
/// the result, calls the trampoline, loads back. The `op_tag` comes
/// from [`VectorOp::reduce_op_tag`] so adding a new reducer = one
/// match arm in `axle_hir::VectorOp`.
fn emit_runtime_reduce<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inputs: &ReduceInputs<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let op_tag = inputs
        .op
        .reduce_op_tag()
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_UNSUPPORTED_OP))?;
    let vec_ty = inputs.vec_ty;
    let elem_ll = vec_ty.get_element_type();
    // Spill slots MUST live in the entry block: dropping the alloca
    // here would re-allocate per loop iteration and stack-overflow
    // any non-trivial reduction inside a hot loop. See
    // `alloc/stack.rs::build_entry_alloca` for the canonical idiom.
    let in_ptr = cg.build_entry_alloca(vec_ty.into(), labels::LL_VEC_REDUCE_IN)?;
    let out_ptr = cg.build_entry_alloca(elem_ll, labels::LL_VEC_REDUCE_OUT)?;
    cg.ir().store(in_ptr, inputs.v)?;
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let void_ty = cg.context.void_type();
    let fn_ty = void_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
    let sym = symbol::simd_reduce_symbol(op_tag, inputs.shape.elem.bit_tag(), inputs.shape.lanes);
    let f = cg.declare_runtime_fn(&sym, fn_ty)?;
    let _ = cg.ir().call(
        f,
        &[in_ptr.into(), out_ptr.into()],
        labels::LL_VEC_REDUCE_OUT,
    )?;
    let loaded = cg.ir().load(elem_ll, out_ptr, labels::LL_VEC_REDUCE_OUT)?;
    Ok(loaded)
}
