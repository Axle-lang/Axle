//! SIMD intrinsic emission helpers.
//!
//! This module exposes a small Rust-level API that targets LLVM's
//! polymorphic vector intrinsics — `llvm.fma.vNTy`,
//! `llvm.vector.reduce.fadd.vNTy`, and friends. Source-level syntax
//! such as `f32x8.fma(a, b, c)` is not yet wired through sema, so
//! these helpers are only reachable via auto-vectorisation transforms
//! and internal builtin dispatch, never directly from user code.
//!
//! Intrinsic names match the canonical LLVM mangling produced by
//! `Function::get_intrinsic_declaration` (e.g. `llvm.fma.v8f32`).
//! All LLVM value labels flow through [`crate::labels`] — never
//! hand-typed here.
//!
//! # SAFETY / invariants
//!
//! Caller is responsible for passing operands whose LLVM types
//! agree (all three FMA operands must be `<lanes x elem>` with the
//! same element kind and lane count). A mismatch produces an
//! `Err(CodegenError::Internal)` from the underlying
//! `build_call`.

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use inkwell::builder::Builder;
use inkwell::module::Module;
use inkwell::types::VectorType;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, VectorValue};
use inkwell::AddressSpace;

/// Mangled name of `llvm.fma` on a vector lane type.
///
/// Returns the canonical `llvm.fma.v<lanes><scalar>` string LLVM
/// would print. Thin wrapper over [`crate::labels::ll_fma_intrinsic`]
/// kept in this module as the SIMD-facing entry point — currently
/// exercised only by the in-module tests, but ready for the first
/// SIMD lowering site that wants the intrinsic name.
#[allow(dead_code)]
pub fn fma_intrinsic_name(lanes: u32, scalar: &str) -> String {
    crate::labels::ll_fma_intrinsic(lanes, scalar)
}

/// Emit an `llvm.fma.vNf{32,64}` call for the three vector
/// operands, returning the resulting vector SSA value.
///
/// All three operands must share the same `VectorType`. The intrinsic
/// is declared lazily on first use within the module. Reserved API:
/// no codegen site invokes it today, but the helper is held in place
/// so SIMD lowering can opt in without re-paving the intrinsic
/// declaration dance.
#[allow(dead_code)]
pub fn build_vec_fma<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    vec_ty: VectorType<'ctx>,
    a: VectorValue<'ctx>,
    b: VectorValue<'ctx>,
    c: VectorValue<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lanes = vec_ty.get_size();
    let elem = vec_ty.get_element_type();
    let scalar = if elem.is_float_type() {
        let ft = elem.into_float_type();
        // Disambiguate f32 vs f64 by comparing against the context's
        // canonical f32 type — `FloatType` doesn't expose a bit-width
        // accessor on inkwell 0.9.
        let f32_ty = module.get_context().f32_type();
        let f64_ty = module.get_context().f64_type();
        if ft == f32_ty {
            "f32"
        } else if ft == f64_ty {
            "f64"
        } else {
            return Err(internal_err(msg::SIMD_FMA_UNSUPPORTED_LANE));
        }
    } else {
        return Err(internal_err(msg::SIMD_FMA_INTEGER_VECTOR));
    };
    let intrinsic_name = fma_intrinsic_name(lanes, scalar);

    // Lazily declare the intrinsic. Its type is `<N x fT> (<N x fT>,
    // <N x fT>, <N x fT>)`.
    let func = module.get_function(&intrinsic_name).unwrap_or_else(|| {
        let _ = AddressSpace::default();
        let fty = vec_ty.fn_type(&[vec_ty.into(), vec_ty.into(), vec_ty.into()], false);
        module.add_function(&intrinsic_name, fty, None)
    });

    let args: [BasicMetadataValueEnum<'ctx>; 3] = [a.into(), b.into(), c.into()];
    let call = builder
        .build_call(func, &args, labels::LL_VEC_FMA)
        .map_err(CodegenError::from)?;
    let val = crate::hir_codegen::ctx::llvm_helpers::call_site_basic(call)
        .ok_or_else(|| internal_err(msg::SIMD_FMA_NO_BASIC_VALUE))?;
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_codegen::types::HirTypeMapper;
    use axle_hir::HirType;
    use inkwell::context::Context;

    /// Carrier helper — drops us into a function with a single basic
    /// block so the builder can emit instructions.
    fn fixture(ctx: &'_ Context) -> (inkwell::module::Module<'_>, inkwell::builder::Builder<'_>) {
        let module = ctx.create_module(labels::LL_TEST_MODULE);
        let void = ctx.void_type();
        let fty = void.fn_type(&[], false);
        let func = module.add_function(labels::LL_TEST_FN, fty, None);
        let bb = ctx.append_basic_block(func, labels::LL_ENTRY_BB);
        let builder = ctx.create_builder();
        builder.position_at_end(bb);
        (module, builder)
    }

    #[test]
    fn fma_intrinsic_name_is_canonical() {
        assert_eq!(fma_intrinsic_name(8, "f32"), "llvm.fma.v8f32");
        assert_eq!(fma_intrinsic_name(4, "f64"), "llvm.fma.v4f64");
    }

    /// Emitting a `f32x8.fma(a, b, c)` lowers to a `call` of
    /// `llvm.fma.v8f32` against three `<8 x float>` operands.
    #[test]
    fn f32x8_fma_call_emits_llvm_fma_v8f32() {
        let ctx = Context::create();
        let (module, builder) = fixture(&ctx);
        let m = HirTypeMapper::new(&ctx);
        let v8f32 = m
            .map(&HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 8,
            })
            .unwrap()
            .into_vector_type();
        let zero = v8f32.const_zero();
        let _ = build_vec_fma(&module, &builder, v8f32, zero, zero, zero).unwrap();
        builder.build_return(None).unwrap();

        // The intrinsic must now be declared on the module.
        assert!(
            module.get_function("llvm.fma.v8f32").is_some(),
            "expected llvm.fma.v8f32 to be declared after build_vec_fma"
        );
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("llvm.fma.v8f32"),
            "IR must reference llvm.fma.v8f32 — got:\n{}",
            ir
        );
        assert!(
            ir.contains("<8 x float>"),
            "IR must mention the <8 x float> operand type — got:\n{}",
            ir
        );
    }

    #[test]
    fn fma_on_integer_vector_is_rejected() {
        let ctx = Context::create();
        let (module, builder) = fixture(&ctx);
        let m = HirTypeMapper::new(&ctx);
        let v4i32 = m
            .map(&HirType::Vec {
                elem: Box::new(HirType::I32),
                lanes: 4,
            })
            .unwrap()
            .into_vector_type();
        let zero = v4i32.const_zero();
        let res = build_vec_fma(&module, &builder, v4i32, zero, zero, zero);
        assert!(res.is_err(), "FMA on integer vector must be rejected");
    }
}
