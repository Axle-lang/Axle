//! Lowering for [`axle_hir::HirCallTarget::VectorBuiltin`].
//!
//! Sema's `vector_builtin` dispatch resolves the surface forms
//! `f32x8.splat(0.0)`, `v.fma(a, b, c)`, `v.sum()`, `f32x8(1.0, …)`,
//! etc. into one HIR call with a `(elem, lanes, op)` triple. This
//! module consumes that triple and emits the matching LLVM vector
//! IR via `inkwell`.
//!
//! ## Mapping
//!
//! | HIR `VectorOp` | LLVM emitted |
//! |---|---|
//! | `Splat` | `insertelement undef, v, 0` + `shufflevector zero-mask` |
//! | `Fma` | `call llvm.fma.vNfM` (lazy declaration) |
//! | `Sum` (float) | `call llvm.vector.reduce.fadd.vNfM (0.0, v)` |
//! | `Sum` (int) | `call llvm.vector.reduce.add.vNiM (v)` |
//! | `LiteralConstruct` | `insertelement` chain (one per lane) |
//! | other ops | `Unsupported` for now — wired in Commit 2 |
//!
//! ## Conventions
//!
//! - LLVM SSA labels go through [`crate::labels::LL_VEC_*`] — never
//!   hand-typed strings, mirroring the `check_no_inline_ll_label.sh`
//!   watchdog.
//! - Intrinsic names go through `ll_*_intrinsic` factories at
//!   [`crate::labels`].
//! - The lane LLVM type is obtained via
//!   [`crate::hir_codegen::types::HirTypeMapper::map`] on the
//!   `HirType::Vec` shape — no hand-rolled `vec_type(lanes)`
//!   inside this module either.
//!
//! ## Safety
//!
//! Each lowering verifies the LLVM type categories it expects. A
//! mismatch surfaces an `internal_err` because sema's dispatch
//! checks should have rejected the call before reaching codegen.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirNodeId, HirType, VectorElem, VectorOp};
use inkwell::types::{BasicType, VectorType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum};

/// Dispatch entry consumed by `super::expr::calls::lower_call`.
///
/// `expr_id` and `result_ty` are passed through for parity with the
/// other call-target arms; today they're consumed only by the
/// stubbed `unsupported` fallback so error messages can stay
/// informative.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    op: VectorOp,
    args: &[HirExpr],
    _result_ty: &HirType,
    _expr_id: HirNodeId,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match op {
        VectorOp::Splat => lower_splat(cg, elem, lanes, args),
        VectorOp::Fma => lower_fma(cg, elem, lanes, args),
        VectorOp::Sum => lower_sum(cg, elem, lanes, args),
        VectorOp::LiteralConstruct => lower_literal_construct(cg, elem, lanes, args),
        // Wired in Commit 2.
        VectorOp::Load
        | VectorOp::Store
        | VectorOp::Max
        | VectorOp::Min
        | VectorOp::Select
        | VectorOp::Shuffle => Err(unsupported(msg::VECTOR_BUILTIN_UNSUPPORTED_OP)),
    }
}

/// Materialise the `<lanes x elem>` LLVM type via the canonical
/// `HirTypeMapper` route — keeps every `Vec` going through one
/// lowering rule.
fn vec_llvm_ty<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
) -> Result<VectorType<'ctx>, CodegenError> {
    let ty = HirType::Vec {
        elem: Box::new(elem.to_hir_type()),
        lanes,
    };
    let mapped = cg.mcg.type_mapper.map(&ty)?;
    if !mapped.is_vector_type() {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }
    Ok(mapped.into_vector_type())
}

/// `Tx<L>.splat(v)` — replicate the scalar `v` across every lane.
/// Pattern: `insertelement undef, v, 0` then `shufflevector` with an
/// all-zeros mask (matches the existing `lower_splat_i8x16`).
fn lower_splat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_UNSUPPORTED_OP));
    }
    let scalar = cg.lower_expr(&args[0])?;
    let vec_ty = vec_llvm_ty(cg, elem, lanes)?;
    let undef = vec_ty.get_undef();
    let zero_i32 = cg.context.i32_type().const_zero();
    let single =
        cg.mcg
            .builder
            .build_insert_element(undef, scalar, zero_i32, labels::LL_VEC_SPLAT)?;
    let mask = cg.context.i32_type().vec_type(lanes).const_zero();
    let splatted =
        cg.mcg
            .builder
            .build_shuffle_vector(single, undef, mask, labels::LL_VEC_SPLAT)?;
    Ok(splatted.into())
}

/// `Tx<L>.fma(a, b, c)` — fused multiply-add. Float-only by the
/// sema E0718 check. Delegates to [`super::simd::build_vec_fma`].
fn lower_fma<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_UNSUPPORTED_OP));
    }
    if !elem.is_float() {
        return Err(internal_err(
            msg::VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA,
        ));
    }
    let vec_ty = vec_llvm_ty(cg, elem, lanes)?;
    let a = cg.lower_expr(&args[0])?.into_vector_value();
    let b = cg.lower_expr(&args[1])?.into_vector_value();
    let c = cg.lower_expr(&args[2])?.into_vector_value();
    super::simd::build_vec_fma(&cg.mcg.module, &cg.mcg.builder, vec_ty, a, b, c)
}

/// `v.sum()` — horizontal reduction to the lane scalar type.
///
/// - Float lanes: `llvm.vector.reduce.fadd.vNfM` requires a start
///   accumulator (passed as `0.0`).
/// - Integer lanes: `llvm.vector.reduce.add.vNiM` (no start arg).
fn lower_sum<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_UNSUPPORTED_OP));
    }
    let v = cg.lower_expr(&args[0])?.into_vector_value();
    let vec_ty = vec_llvm_ty(cg, elem, lanes)?;
    let elem_ll = vec_ty.get_element_type();
    let scalar_tag = scalar_tag_for(elem);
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
        super::ctx::llvm_helpers::call_site_basic(site)
            .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))
    } else {
        // Integer: `llvm.vector.reduce.add.vN i M` (signed = unsigned
        // for plain `add`; the wrap convention matches Axle's i32
        // arith semantics).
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
        super::ctx::llvm_helpers::call_site_basic(site)
            .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))
    }
}

/// `Tx<L>(v0, v1, …, v{L-1})` — literal-list constructor. Chains
/// `insertelement` from a constant-undef base to fill each lane.
fn lower_literal_construct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() as u32 != lanes {
        return Err(internal_err(msg::VECTOR_BUILTIN_UNSUPPORTED_OP));
    }
    let vec_ty = vec_llvm_ty(cg, elem, lanes)?;
    let mut cur: BasicValueEnum<'ctx> = vec_ty.get_undef().into();
    for (i, arg) in args.iter().enumerate() {
        let val = cg.lower_expr(arg)?;
        let idx = cg.context.i32_type().const_int(i as u64, false);
        let next = cg.mcg.builder.build_insert_element(
            cur.into_vector_value(),
            val,
            idx,
            labels::LL_VEC_SPLAT,
        )?;
        cur = next.into();
    }
    Ok(cur)
}

/// `i8` / `i16` / `i32` / `i64` / `f32` / `f64` → the LLVM intrinsic
/// "scalar tag" — `"i8"`, `"f32"`, etc. Used by the
/// `ll_reduce_*_intrinsic` factories.
fn scalar_tag_for(elem: VectorElem) -> &'static str {
    match elem {
        VectorElem::I8 => "i8",
        VectorElem::I16 => "i16",
        VectorElem::I32 => "i32",
        VectorElem::I64 => "i64",
        VectorElem::F32 => "f32",
        VectorElem::F64 => "f64",
    }
}
