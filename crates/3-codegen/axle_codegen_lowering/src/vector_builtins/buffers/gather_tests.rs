//! IR tests of the gather: the lanes are guarded on every target, and read as one
//! `llvm.masked.gather` only where the target has a gather instruction.

use axle_common::{Mutability, SimdCapabilities};
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
use axle_hir_core::verdict::{HirLenSource, SlotClass};

use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirLocal, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::ir::Context;

use crate::error::CodegenError;
use crate::{compile_hir_to_module_with_meta_and_opts, CodegenOptions};

/// The element count of the table the fixtures gather from.
const TABLE_ELEMENTS: u64 = 16;
/// The lane count of the gathered vector.
const LANES: u32 = 8;

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

/// `fn g(i : i32) { let a : i32[16]; <gather of a at i, i, …> }`, the call
/// stamped with `table_len`.
fn gather_program(table_len: HirLenSource) -> HirProgram {
    let table_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(TABLE_ELEMENTS),
    };
    let table = LocalId::new(0);
    let shape = VectorShape::new(VectorElem::I32, LANES);
    let mut args = vec![expr(table_ty.clone(), HirExprKind::Local(table))];
    args.extend((0..LANES).map(|_| expr(HirType::I32, HirExprKind::Param(ParamId::new(0)))));
    let mut effect = CallEffect::default();
    effect.set_buffer_len(table_len);
    let gather = expr(
        shape.vec(),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin {
                shape,
                op: VectorOp::Gather,
            },
            args,
            callee_span: Span::dummy(),
            effect,
        }),
    );
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: table,
                name: "a".into(),
                ty: table_ty.clone(),
                init: None,
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::Expression(gather), Span::dummy()),
    ];
    let function = HirFunction {
        name: "g".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "i".into(),
            ty: HirType::I32,
            ..Default::default()
        }],
        return_type: HirType::Unit,
        locals: vec![HirLocal {
            id: table,
            name: "a".into(),
            ty: table_ty,
            slot_class: SlotClass::Alloca,
            ..Default::default()
        }],
        body: HirBlock::new(stmts, Span::dummy()),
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
        "gather",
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
fn test_gather_on_a_target_with_avx2_reads_one_masked_gather_after_the_guards() {
    let ir = compile(
        &gather_program(HirLenSource::Const(TABLE_ELEMENTS)),
        with_avx2(),
    )
    .expect("the gather compiles");
    assert!(
        ir.contains("@llvm.masked.gather.v8i32.v8p0"),
        "an AVX2 target reads the lanes through the gather intrinsic — IR:\n{ir}"
    );
    assert!(
        ir.contains("axle_panic_oob"),
        "every lane keeps its guard — IR:\n{ir}"
    );
}

#[test]
fn test_gather_on_the_baseline_target_reads_each_lane_and_inserts_it() {
    let ir = compile(
        &gather_program(HirLenSource::Const(TABLE_ELEMENTS)),
        SimdCapabilities::baseline(),
    )
    .expect("the gather compiles");
    assert!(
        !ir.contains("llvm.masked.gather"),
        "the baseline has no gather instruction — IR:\n{ir}"
    );
    assert_eq!(
        ir.matches("insertelement").count(),
        LANES as usize,
        "one insertion per lane — IR:\n{ir}"
    );
    assert!(
        ir.contains("axle_panic_oob"),
        "every lane keeps its guard — IR:\n{ir}"
    );
}

#[test]
fn test_gather_without_a_constant_count_is_an_internal_error() {
    let errors = compile(&gather_program(HirLenSource::Unknown), with_avx2())
        .expect_err("a gather with no count to guard against is refused");
    assert!(
        errors
            .iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "expected a typed internal error, got {errors:?}"
    );
}

/// The gather states one element's alignment, and every lane's guard runs
/// before any lane is read: a vector-wide alignment is unproved, and a read
/// before the guards could touch an address the source traps on.
#[test]
fn test_gather_states_element_alignment_and_guards_before_reading() {
    let ir = compile(
        &gather_program(HirLenSource::Const(TABLE_ELEMENTS)),
        with_avx2(),
    )
    .expect("the gather compiles");
    // The *call*, not the module-level `declare`: a declaration sits above
    // every body and would make both the arguments and the ordering below
    // read off the wrong line.
    const INTRINSIC_CALL: &str = "call <8 x i32> @llvm.masked.gather";
    let call = ir
        .lines()
        .find(|line| line.contains(INTRINSIC_CALL))
        .unwrap_or_else(|| panic!("no masked gather — IR:\n{ir}"));
    assert!(
        call.contains(", i32 1,"),
        "the alignment operand is one element, never the vector's: {call}"
    );
    let trap = ir
        .find("call void @axle_panic_oob")
        .unwrap_or_else(|| panic!("no lane guard — IR:\n{ir}"));
    let read = ir
        .find(INTRINSIC_CALL)
        .unwrap_or_else(|| panic!("no masked gather — IR:\n{ir}"));
    assert!(
        trap < read,
        "every lane guard must run before the gather reads anything — IR:\n{ir}"
    );
}
