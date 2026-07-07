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
use axle_codegen_kernel::expect_vector;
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
    let func = module.get_function(&intrinsic_name).unwrap_or_else(|| {
        let fty = vec_ty.fn_type(&[vec_ty.into(), vec_ty.into(), vec_ty.into()], false);
        module.add_function(&intrinsic_name, fty, None)
    });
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
