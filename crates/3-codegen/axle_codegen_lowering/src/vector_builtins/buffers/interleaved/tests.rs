//! IR tests of the interleaved load: one wide read of whole records and one
//! shuffle that keeps the named member, and a typed refusal for a member the
//! record does not hold.

use axle_common::{DataInit, Mutability};
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, HirAllocStrategy, HirLenSource};

use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirNewArray};
use axle_hir::program::{HirFunction, HirLocal, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::CodegenError;

/// Lanes of the loaded vector.
const LANES: u32 = 8;
/// Elements in one record of the buffer the fixtures read.
const RECORD: u8 = 3;
/// Records the fixtures' buffer holds.
const RECORDS: u64 = 8;

fn int(value: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(value),
    )
}

/// `let buf = new i32[24]; i32x8::loadInterleaved<stride, member>(buf, 0);`.
fn interleaved_program(stride: u8, member: u8) -> HirProgram {
    let buf_ty = HirType::HeapOwned(Box::new(HirType::I32));
    let buf_local = LocalId::new(0);
    let elements = RECORDS * u64::from(RECORD);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        buf_ty.clone(),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(elements.into())),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let buffer = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        buf_ty.clone(),
        HirExprKind::Local(buf_local),
    );
    let mut effect = CallEffect::default();
    effect.set_buffer_len(HirLenSource::Const(elements));
    let load = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: LANES,
        },
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::I32, LANES),
                op: VectorOp::LoadInterleaved { stride, member },
            },
            args: vec![buffer, int(0)],
            callee_span: Span::dummy(),
            effect,
        }),
    );
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: buf_local,
                name: "buf".into(),
                ty: buf_ty.clone(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::Expression(load), Span::dummy()),
    ];
    let f = HirFunction {
        name: "g".into(),
        return_type: HirType::Unit,
        locals: vec![HirLocal {
            id: buf_local,
            name: "buf".into(),
            ty: buf_ty,
            static_buf_count: Some(elements),
            ..Default::default()
        }],
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    hir
}

#[test]
fn test_load_interleaved_reads_the_records_whole_and_keeps_one_member() {
    let hir = interleaved_program(RECORD, 1);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    let ir = module.ir_text();
    assert!(
        ir.contains("load <24 x i32>"),
        "the records must be one wide read — IR:\n{ir}"
    );
    assert!(
        ir.contains("<8 x i32> <i32 1, i32 4, i32 7, i32 10, i32 13, i32 16, i32 19, i32 22>"),
        "the member must be picked every stride elements — IR:\n{ir}"
    );
}

#[test]
fn test_load_interleaved_member_zero_starts_at_the_first_element_of_each_record() {
    let hir = interleaved_program(RECORD, 0);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
    let ir = module.ir_text();
    assert!(
        ir.contains("<8 x i32> <i32 0, i32 3, i32 6, i32 9, i32 12, i32 15, i32 18, i32 21>"),
        "IR:\n{ir}"
    );
}

#[test]
fn test_load_interleaved_with_a_member_outside_the_record_is_an_internal_error() {
    let hir = interleaved_program(RECORD, RECORD);
    let ctx = Context::new();
    let errs = compile_hir_to_module(&hir, &ctx, "t")
        .expect_err("a member past the record must be refused");
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "expected a typed internal error, got {errs:?}"
    );
}

#[test]
fn test_load_interleaved_with_a_record_of_one_element_is_an_internal_error() {
    let hir = interleaved_program(1, 0);
    let ctx = Context::new();
    let errs = compile_hir_to_module(&hir, &ctx, "t")
        .expect_err("a record of one element interleaves nothing");
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "expected a typed internal error, got {errs:?}"
    );
}

/// The wide read states the element's alignment, never the bundle's: it starts
/// at a free element index, so only `i * sizeof(T)` is guaranteed.
#[test]
fn test_load_interleaved_reads_the_records_at_the_element_alignment() {
    let hir = interleaved_program(RECORD, 1);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
    let ir = module.ir_text();
    let load = ir
        .lines()
        .find(|line| line.contains("load <24 x i32>"))
        .unwrap_or_else(|| panic!("no wide read — IR:\n{ir}"));
    assert!(
        load.contains(", align 4"),
        "a wide read at a free element index is four-byte aligned, got: {load}"
    );
    assert!(
        !load.contains(", align 32"),
        "the bundle's own 32-byte alignment is not proved by `[i]`: {load}"
    );
}
