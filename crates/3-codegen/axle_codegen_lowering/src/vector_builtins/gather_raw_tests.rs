//! IR tests of the raw-address gather: no lane is guarded, and the lanes are read
//! as one `llvm.masked.gather` only where the target has a gather instruction.

use axle_common::SimdCapabilities;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::ir::Context;

use crate::error::CodegenError;
use crate::{compile_hir_to_module_with_meta_and_opts, CodegenOptions};

/// The lane count of the gathered vector.
const LANES: u32 = 8;

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

/// `fn g(a : i64) { <gatherAddresses of a, a, …> }`, each lane address
/// `address` instead when one is given.
fn gather_program(address: Option<HirExpr>) -> HirProgram {
    let shape = VectorShape::new(VectorElem::U32, LANES);
    let args = (0..LANES)
        .map(|_| {
            address
                .clone()
                .unwrap_or_else(|| expr(HirType::I64, HirExprKind::Param(ParamId::new(0))))
        })
        .collect();
    let gather = expr(
        shape.vec(),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin {
                shape,
                op: VectorOp::GatherAddresses,
            },
            args,
            callee_span: Span::dummy(),
            effect: Default::default(),
        }),
    );
    let function = HirFunction {
        name: "g".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "a".into(),
            ty: HirType::I64,
            ..Default::default()
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(gather), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(function);
    hir
}

fn compile(hir: &HirProgram, simd: SimdCapabilities) -> Result<String, Vec<CodegenError>> {
    let ctx = Context::new();
    let opts = CodegenOptions {
        simd,
        ..Default::default()
    };
    let module = compile_hir_to_module_with_meta_and_opts(
        hir,
        &ctx,
        "gather_raw",
        &StdlibMetadata::with_defaults(),
        opts,
    )?;
    module.verify().expect("the emitted IR verifies");
    Ok(module.ir_text())
}

fn with_avx2() -> SimdCapabilities {
    SimdCapabilities::from_feature_string("+avx2,+fma")
}

#[test]
fn test_gather_addresses_on_a_target_with_avx2_reads_one_masked_gather_and_no_guard() {
    let ir = compile(&gather_program(None), with_avx2()).expect("the gather compiles");
    assert!(
        ir.contains("@llvm.masked.gather.v8i32.v8p0"),
        "an AVX2 target reads the lanes through the gather intrinsic — IR:\n{ir}"
    );
    assert!(
        !ir.contains("axle_panic_oob"),
        "a raw read carries no bounds guard — IR:\n{ir}"
    );
    assert_eq!(
        ir.matches("inttoptr").count(),
        LANES as usize,
        "one pointer per lane address — IR:\n{ir}"
    );
}

#[test]
fn test_gather_addresses_on_the_baseline_target_reads_each_lane_unaligned_and_inserts_it() {
    let ir =
        compile(&gather_program(None), SimdCapabilities::baseline()).expect("the gather compiles");
    assert!(
        !ir.contains("llvm.masked.gather"),
        "the baseline has no gather instruction — IR:\n{ir}"
    );
    assert_eq!(
        ir.matches("insertelement").count(),
        LANES as usize,
        "one insertion per lane — IR:\n{ir}"
    );
    assert_eq!(
        ir.matches("load i32, ptr").count(),
        LANES as usize,
        "one element load per lane — IR:\n{ir}"
    );
    assert!(
        ir.contains("align 1"),
        "a raw read claims no alignment — IR:\n{ir}"
    );
}

#[test]
fn test_gather_addresses_with_a_lane_address_that_is_not_an_integer_is_an_internal_error() {
    let float_address = expr(HirType::F64, HirExprKind::FloatLiteral(1.0));
    let errors = compile(&gather_program(Some(float_address)), with_avx2())
        .expect_err("a lane address that is not an integer is refused");
    assert!(
        errors
            .iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "expected a typed internal error, got {errors:?}"
    );
}
