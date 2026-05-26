//! Horizontal reductions: `Sum` / `Max` / `Min`.
//!
//! For each (elem, lanes, op) we either:
//! - call the multi-versioned runtime trampoline
//!   `__axle_simd_reduce_<op>_<elem>x<lanes>` when registered
//!   (currently the four float shapes f32x4/f32x8/f64x2/f64x4 for
//!   `sum`, plus `max`/`min` via baseline kernels), or
//! - emit the inline `llvm.vector.reduce.*` intrinsic, which LLVM
//!   legalises per the compile-time `target-features` baseline.

use super::{has_runtime_kernel, vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirExpr, VectorElem};
use inkwell::types::{BasicType, VectorType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, VectorValue};
use inkwell::AddressSpace;

/// `v.sum()` — float lanes use `fadd` reduce (needs a `0.0` start
/// accumulator); integer lanes use `add` reduce (no start).
pub(super) fn lower_sum<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v = cg.lower_expr(&args[0])?.into_vector_value();
    let vec_ty = vec_llvm_ty(cg, elem, lanes)?;
    if has_runtime_kernel(elem, lanes) && elem.is_float() {
        return emit_runtime_reduce(cg, elem, lanes, vec_ty, "fadd", v);
    }
    let elem_ll = vec_ty.get_element_type();
    let scalar_tag = elem.name();
    if elem.is_float() {
        let intrinsic_name = labels::ll_reduce_fadd_intrinsic(lanes, scalar_tag);
        let fn_ty = elem_ll.fn_type(&[elem_ll.into(), vec_ty.into()], false);
        let func = cg
            .mcg
            .module
            .get_function(&intrinsic_name)
            .unwrap_or_else(|| cg.mcg.module.add_function(&intrinsic_name, fn_ty, None));
        let zero = elem_ll.into_float_type().const_zero();
        let args: [BasicMetadataValueEnum<'ctx>; 2] = [zero.into(), v.into()];
        let site = cg
            .mcg
            .builder
            .build_call(func, &args, labels::LL_VEC_REDUCE_FADD)?;
        crate::hir_codegen::ctx::llvm_helpers::call_site_basic(site)
            .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))
    } else {
        let intrinsic_name = labels::ll_reduce_iadd_intrinsic(lanes, scalar_tag);
        let fn_ty = elem_ll.fn_type(&[vec_ty.into()], false);
        let func = cg
            .mcg
            .module
            .get_function(&intrinsic_name)
            .unwrap_or_else(|| cg.mcg.module.add_function(&intrinsic_name, fn_ty, None));
        let args: [BasicMetadataValueEnum<'ctx>; 1] = [v.into()];
        let site = cg
            .mcg
            .builder
            .build_call(func, &args, labels::LL_VEC_REDUCE_FADD)?;
        crate::hir_codegen::ctx::llvm_helpers::call_site_basic(site)
            .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))
    }
}

/// `v.max()` / `v.min()` — horizontal reduction to the lane scalar.
/// Float lanes: `llvm.vector.reduce.fmax/fmin.vNfM` (or runtime
/// trampoline for the four wired shapes). Integer lanes:
/// `llvm.vector.reduce.smax/smin.vNiM` — Axle treats integer vectors
/// as signed by default (matches scalar `i32` / `i64` semantics).
pub(super) fn lower_reduce_minmax<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    args: &[HirExpr],
    is_max: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v = cg.lower_expr(&args[0])?.into_vector_value();
    let vec_ty = vec_llvm_ty(cg, elem, lanes)?;
    if has_runtime_kernel(elem, lanes) && elem.is_float() {
        let op_tag = if is_max { "fmax" } else { "fmin" };
        return emit_runtime_reduce(cg, elem, lanes, vec_ty, op_tag, v);
    }
    let elem_ll = vec_ty.get_element_type();
    let tag = elem.name();
    let (intrinsic_name, label) = if elem.is_float() {
        if is_max {
            (
                labels::ll_reduce_fmax_intrinsic(lanes, tag),
                labels::LL_VEC_REDUCE_FMAX,
            )
        } else {
            (
                labels::ll_reduce_fmin_intrinsic(lanes, tag),
                labels::LL_VEC_REDUCE_FMIN,
            )
        }
    } else if is_max {
        (
            labels::ll_reduce_smax_intrinsic(lanes, tag),
            labels::LL_VEC_REDUCE_FMAX,
        )
    } else {
        (
            labels::ll_reduce_smin_intrinsic(lanes, tag),
            labels::LL_VEC_REDUCE_FMIN,
        )
    };
    let fn_ty = elem_ll.fn_type(&[vec_ty.into()], false);
    let func = cg
        .mcg
        .module
        .get_function(&intrinsic_name)
        .unwrap_or_else(|| cg.mcg.module.add_function(&intrinsic_name, fn_ty, None));
    let metadata: [BasicMetadataValueEnum<'ctx>; 1] = [v.into()];
    let site = cg.mcg.builder.build_call(func, &metadata, label)?;
    crate::hir_codegen::ctx::llvm_helpers::call_site_basic(site)
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))
}

/// Emit a call to `__axle_simd_reduce_<op>_<elem>x<lanes>(in*, out*)`.
/// Spills the input vector to an alloca, allocates a scalar slot for
/// the result, calls the trampoline, loads back.
fn emit_runtime_reduce<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    vec_ty: VectorType<'ctx>,
    op_tag: &str,
    v: VectorValue<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_ll = vec_ty.get_element_type();
    let builder = &cg.mcg.builder;
    let in_ptr = builder.build_alloca(vec_ty, labels::LL_VEC_REDUCE_FADD)?;
    let out_ptr = builder.build_alloca(elem_ll, labels::LL_VEC_REDUCE_FADD)?;
    builder.build_store(in_ptr, v)?;
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let void_ty = cg.context.void_type();
    let fn_ty = void_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
    let sym = symbol::simd_reduce_symbol(op_tag, elem.name(), lanes);
    let f = cg.declare_runtime_fn(&sym, fn_ty);
    let _ = cg.mcg.builder.build_call(
        f,
        &[in_ptr.into(), out_ptr.into()],
        labels::LL_VEC_REDUCE_FADD,
    )?;
    let loaded = cg
        .mcg
        .builder
        .build_load(elem_ll, out_ptr, labels::LL_VEC_REDUCE_FADD)?;
    Ok(loaded)
}
