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
use axle_codegen_kernel::{expect_float_type, expect_vector, get_or_declare_fn};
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
        let func = get_or_declare_fn(&cg.mcg.module, &intrinsic_name, fn_ty)?;
        let zero =
            expect_float_type(elem_ll, "vec fadd-reduce accumulator lane is a float")?.const_zero();
        let args: [BasicMetadataValueEnum<'ctx>; 2] = [zero.into(), v.into()];
        let site = cg.ir().call(func, &args, labels::LL_VEC_REDUCE_FADD)?;
        finish_reduce(cg, site)
    } else {
        let intrinsic_name = labels::ll_reduce_iadd_intrinsic(shape.lanes, scalar_tag);
        let fn_ty = elem_ll.fn_type(&[vec_ty.into()], false);
        let func = get_or_declare_fn(&cg.mcg.module, &intrinsic_name, fn_ty)?;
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
    let func = get_or_declare_fn(&cg.mcg.module, &intrinsic_name, fn_ty)?;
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

#[cfg(test)]
mod tests {
    use crate::hir_codegen::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, VectorElem, VectorOp, VectorShape,
    };
    use inkwell::context::Context;

    fn sp() -> Span {
        Span::dummy()
    }

    fn splat(shape: VectorShape, scalar: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape,
                    op: VectorOp::Splat,
                },
                args: vec![scalar],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn scalar_lit(elem: VectorElem, v: i128) -> HirExpr {
        if elem.is_float() {
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                elem.to_hir_type(),
                HirExprKind::FloatLiteral(v as f64),
            )
        } else {
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                elem.to_hir_type(),
                HirExprKind::IntLiteral(v),
            )
        }
    }

    fn reduce_call(shape: VectorShape, op: VectorOp) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.elem.to_hir_type(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape, op },
                args: vec![splat(shape, scalar_lit(shape.elem, 2))],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn compile(shape: VectorShape, op: VectorOp, name: &str) -> String {
        let f = HirFunction {
            name: "f".into(),
            return_type: shape.elem.to_hir_type(),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(reduce_call(shape, op))),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, name).expect("reduce must compile");
        module.verify().expect("reduce IR must verify");
        module.print_to_string().to_string()
    }

    /// `f32x4.sum()` is one of the shapes wired to
    /// `SIMD_DISPATCH_SHAPES` — must route through the runtime
    /// trampoline, not the inline `fadd` reduce intrinsic.
    #[test]
    fn test_lower_sum_registered_float_shape_emits_runtime_trampoline_call() {
        let shape = VectorShape::new(VectorElem::F32, 4);
        let ir = compile(shape, VectorOp::Sum, "sum_runtime");
        assert!(
            ir.contains("call void @__axle_simd_reduce_fadd_f32x4"),
            "sum on a registered float shape must call the fadd trampoline:\n{ir}"
        );
        assert!(
            !ir.contains("llvm.vector.reduce.fadd"),
            "the runtime-trampoline path must not also emit the inline reduce intrinsic:\n{ir}"
        );
    }

    /// `f32x2` has no registered runtime kernel — falls back to
    /// `llvm.vector.reduce.fadd.v2f32`, seeded with a `0.0` accumulator.
    #[test]
    fn test_lower_sum_unregistered_float_shape_emits_fadd_intrinsic() {
        let shape = VectorShape::new(VectorElem::F32, 2);
        let ir = compile(shape, VectorOp::Sum, "sum_intrinsic");
        assert!(
            ir.contains("@llvm.vector.reduce.fadd.v2f32(float"),
            "an unregistered float shape must inline the fadd reduce:\n{ir}"
        );
        assert!(
            !ir.contains("__axle_simd_reduce_"),
            "no runtime trampoline symbol should appear for an unregistered shape:\n{ir}"
        );
    }

    /// Integer `sum()` never has a runtime kernel (only the four float
    /// shapes are wired) — always the plain `add` reduce, no
    /// accumulator seed.
    #[test]
    fn test_lower_sum_integer_shape_emits_iadd_intrinsic() {
        let shape = VectorShape::new(VectorElem::I32, 4);
        let ir = compile(shape, VectorOp::Sum, "sum_int");
        assert!(
            ir.contains("@llvm.vector.reduce.add.v4i32("),
            "integer sum must lower to the plain add reduce, not fadd:\n{ir}"
        );
    }

    /// Signed-integer `max()` picks the `smax` reduce opcode.
    #[test]
    fn test_lower_reduce_max_signed_integer_emits_smax_intrinsic() {
        let shape = VectorShape::new(VectorElem::I32, 4);
        let ir = compile(shape, VectorOp::Max, "max_signed");
        assert!(
            ir.contains("@llvm.vector.reduce.smax.v4i32("),
            "a signed integer max must use smax:\n{ir}"
        );
        assert!(
            !ir.contains("umax"),
            "a signed shape must never emit the unsigned opcode:\n{ir}"
        );
    }

    /// Unsigned-integer `min()` picks the `umin` reduce opcode — the
    /// signedness-to-opcode mapping is the fact this test locks.
    #[test]
    fn test_lower_reduce_min_unsigned_integer_emits_umin_intrinsic() {
        let shape = VectorShape::new(VectorElem::U16, 8);
        let ir = compile(shape, VectorOp::Min, "min_unsigned");
        assert!(
            ir.contains("@llvm.vector.reduce.umin.v8i16("),
            "an unsigned integer min must use umin:\n{ir}"
        );
        assert!(
            !ir.contains("smin"),
            "an unsigned shape must never emit the signed opcode:\n{ir}"
        );
    }

    /// `f64x4.max()` is registered — locks the `fmax` trampoline symbol
    /// for the second wired element kind.
    #[test]
    fn test_lower_reduce_max_registered_f64_shape_uses_fmax_trampoline() {
        let shape = VectorShape::new(VectorElem::F64, 4);
        let ir = compile(shape, VectorOp::Max, "max_f64_runtime");
        assert!(
            ir.contains("call void @__axle_simd_reduce_fmax_f64x4"),
            "the f64x4 max trampoline symbol must be exact:\n{ir}"
        );
    }
}
