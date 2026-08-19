//! Fused multiply-add lowering — float-only by the sema E0718 check.
//!
//! Two paths:
//! - When the shape has a multi-versioned runtime kernel registered
//!   in `axle_runtime::simd_dispatch::fma` (currently
//!   f32x4/f32x8/f64x2/f64x4), emit a `call` to the pointer-ABI
//!   trampoline `__axle_simd_fma_<elem>x<lanes>` so the runtime
//!   CPU-feature probe picks AVX2 / FMA / AVX-512 transparently.
//! - Otherwise, emit the inline `llvm.fma.vNfM` intrinsic — LLVM
//!   legalises per the compile-time `target-features` baseline.

use super::{has_runtime_kernel, vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers;
use crate::hir_codegen::optimization::fast_math;
use crate::labels;
use axle_codegen_kernel::{expect_vector, get_or_declare_fn};
use axle_common::abi::symbol;
use axle_hir::{HirExpr, VectorShape};
use inkwell::types::VectorType;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, VectorValue};
use inkwell::AddressSpace;

/// FMA operand bundle — every per-op `emit_*_fma` consumes the same
/// `(shape, llvm vector type, three operand SSA values)` quintuple.
/// Wrapping kills the 6-positional-arg signature and lets both
/// emission paths share one constructor.
struct FmaInputs<'ctx> {
    shape: VectorShape,
    vec_ty: VectorType<'ctx>,
    a: VectorValue<'ctx>,
    b: VectorValue<'ctx>,
    c: VectorValue<'ctx>,
}

pub(super) fn lower_fma<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    if !shape.elem.is_float() {
        return Err(internal_err(
            msg::VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA,
        ));
    }
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let a = expect_vector(
        cg.lower_expr(&args[0])?,
        "fma multiplicand operand lowers to a float vector",
    )?;
    let b = expect_vector(
        cg.lower_expr(&args[1])?,
        "fma multiplier operand lowers to a float vector",
    )?;
    let c = expect_vector(
        cg.lower_expr(&args[2])?,
        "fma addend operand lowers to a float vector",
    )?;
    let inputs = FmaInputs {
        shape,
        vec_ty,
        a,
        b,
        c,
    };
    if has_runtime_kernel(shape) {
        emit_runtime_fma(cg, &inputs)
    } else {
        emit_llvm_fma(cg, &inputs)
    }
}

/// Emit `call llvm.fma.v<lanes>f<bits>(a, b, c)` against the inline
/// intrinsic. Used as the fallback when no multi-versioned runtime
/// kernel is registered for the shape. `inputs.shape.elem` is
/// guaranteed `F32` or `F64` by the sema E0718 check; the caller
/// (`lower_fma`) also rejects integer shapes before reaching here.
fn emit_llvm_fma<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    inputs: &FmaInputs<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let intrinsic_name = labels::ll_fma_intrinsic(inputs.shape.lanes, inputs.shape.elem.bit_tag());
    let module = &cg.mcg.module;
    let vec_ty = inputs.vec_ty;
    let fty = vec_ty.fn_type(&[vec_ty.into(), vec_ty.into(), vec_ty.into()], false);
    let func = get_or_declare_fn(module, &intrinsic_name, fty)?;
    let metadata: [BasicMetadataValueEnum<'ctx>; 3] =
        [inputs.a.into(), inputs.b.into(), inputs.c.into()];
    let call = cg.ir().call(func, &metadata, labels::LL_VEC_FMA)?;
    let basic = llvm_helpers::call_site_basic(call)
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))?;
    // Under `@fast`, `reassoc`/`contract` let a chain of `fma`s (an
    // unrolled dot-product) reassociate; a no-op under `Contract`.
    fast_math::apply_to_value(basic, cg.state.bindings.current_fp_mode);
    Ok(basic)
}

/// Emit a call to `__axle_simd_fma_<elem>x<lanes>(a*, b*, c*, out*)`.
/// Allocates four `<lanes x elem>` slots on the entry block, spills
/// the three input vectors, declares the runtime symbol lazily, and
/// loads the result back. The alloca+spill is what the source-level
/// `let v : f32x8 = …` already pays for; we just borrow its address
/// instead of materialising a fresh memory roundtrip.
fn emit_runtime_fma<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inputs: &FmaInputs<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let vec_ty = inputs.vec_ty;
    // Spill slots MUST live in the entry block — matches the doc
    // comment above and `alloc/stack.rs::build_entry_alloca`'s rule.
    // Emitting the alloca at the current insert point re-allocates a
    // fresh stack slot per loop iteration, overflowing the stack on
    // any hot SIMD kernel.
    let a_ptr = cg.build_entry_alloca(vec_ty.into(), labels::LL_VEC_FMA_A)?;
    let b_ptr = cg.build_entry_alloca(vec_ty.into(), labels::LL_VEC_FMA_B)?;
    let c_ptr = cg.build_entry_alloca(vec_ty.into(), labels::LL_VEC_FMA_C)?;
    let out_ptr = cg.build_entry_alloca(vec_ty.into(), labels::LL_VEC_FMA_OUT)?;
    cg.ir().store(a_ptr, inputs.a)?;
    cg.ir().store(b_ptr, inputs.b)?;
    cg.ir().store(c_ptr, inputs.c)?;

    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let void_ty = cg.context.void_type();
    let fn_ty = void_ty.fn_type(
        &[ptr_ty.into(), ptr_ty.into(), ptr_ty.into(), ptr_ty.into()],
        false,
    );
    let sym = symbol::simd_fma_symbol(inputs.shape.elem.bit_tag(), inputs.shape.lanes);
    let f = cg.declare_runtime_fn(&sym, fn_ty)?;
    let _ = cg.ir().call(
        f,
        &[a_ptr.into(), b_ptr.into(), c_ptr.into(), out_ptr.into()],
        labels::LL_VEC_FMA,
    )?;
    let loaded = cg.ir().load(vec_ty, out_ptr, labels::LL_VEC_FMA_OUT)?;
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use crate::error::CodegenError;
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

    fn scalar_lit(elem: VectorElem, v: f64) -> HirExpr {
        if elem.is_float() {
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                elem.to_hir_type(),
                HirExprKind::FloatLiteral(v),
            )
        } else {
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                elem.to_hir_type(),
                HirExprKind::IntLiteral(v as i128),
            )
        }
    }

    fn fma_call(shape: VectorShape) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape,
                    op: VectorOp::Fma,
                },
                args: vec![
                    splat(shape, scalar_lit(shape.elem, 1.0)),
                    splat(shape, scalar_lit(shape.elem, 2.0)),
                    splat(shape, scalar_lit(shape.elem, 3.0)),
                ],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn fn_returning(shape: VectorShape, body: HirExpr) -> HirFunction {
        HirFunction {
            name: "f".into(),
            return_type: shape.vec(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(body)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        }
    }

    fn compile(shape: VectorShape, body: HirExpr, name: &str) -> String {
        let mut hir = HirProgram::new();
        hir.push_function(fn_returning(shape, body));
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, name).expect("fma must compile");
        module.verify().expect("fma IR must verify");
        module.print_to_string().to_string()
    }

    /// `f32x4` is one of the four shapes wired to
    /// `axle_common::limits::SIMD_DISPATCH_SHAPES`, so `v.fma(a, b, c)`
    /// must route through the CPU-dispatched runtime trampoline instead
    /// of inlining `llvm.fma`.
    #[test]
    fn test_lower_fma_registered_shape_emits_runtime_trampoline_call() {
        let shape = VectorShape::new(VectorElem::F32, 4);
        let ir = compile(shape, fma_call(shape), "fma_runtime");
        assert!(
            ir.contains("call void @__axle_simd_fma_f32x4"),
            "a shape with a registered runtime kernel must call the trampoline:\n{ir}"
        );
        assert!(
            !ir.contains("llvm.fma.v4f32"),
            "the runtime-trampoline path must not also declare the inline intrinsic:\n{ir}"
        );
    }

    /// `f32x2` has no registered runtime kernel (only 4/8-lane f32 and
    /// 2/4-lane f64 are wired) — must fall back to the inline
    /// `llvm.fma.v2f32` intrinsic.
    #[test]
    fn test_lower_fma_unregistered_shape_emits_llvm_intrinsic() {
        let shape = VectorShape::new(VectorElem::F32, 2);
        let ir = compile(shape, fma_call(shape), "fma_intrinsic");
        assert!(
            ir.contains("@llvm.fma.v2f32(<2 x float>"),
            "an unregistered shape must inline llvm.fma with the exact intrinsic name:\n{ir}"
        );
        assert!(
            !ir.contains("__axle_simd_fma_"),
            "no runtime trampoline symbol should appear for an unregistered shape:\n{ir}"
        );
    }

    /// `f64x2` IS registered — locks the other element kind's mangled
    /// trampoline symbol against a `f32`/`f64` mix-up in
    /// `symbol::simd_fma_symbol`.
    #[test]
    fn test_lower_fma_registered_f64_shape_uses_f64_trampoline_symbol() {
        let shape = VectorShape::new(VectorElem::F64, 2);
        let ir = compile(shape, fma_call(shape), "fma_f64_runtime");
        assert!(
            ir.contains("call void @__axle_simd_fma_f64x2"),
            "the f64x2 trampoline symbol must be exact:\n{ir}"
        );
    }

    /// `VectorOp::Fma` on an integer shape is rejected upstream by sema's
    /// E0718 check; if it reaches codegen anyway (a synthesised HIR site
    /// bypassing sema) the lowering must surface a typed internal error
    /// rather than emit nonsensical float IR over integer lanes.
    #[test]
    fn test_lower_fma_integer_shape_returns_internal_err() {
        let shape = VectorShape::new(VectorElem::I32, 4);
        let mut hir = HirProgram::new();
        hir.push_function(fn_returning(shape, fma_call(shape)));
        let ctx = Context::create();
        let errs = compile_hir_to_module(&hir, &ctx, "fma_int")
            .expect_err("an integer-element fma must be rejected");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "expected a typed internal error, got {errs:?}"
        );
    }
}
