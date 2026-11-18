//! IR tests of the lane `load` / `store` address: the GEP shape is read off the
//! length the call carries, never off the declaring local.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    ArrayCountCheck, CallEffect, DataInit, HirAllocStrategy, HirBlock, HirCallExpr, HirCallTarget,
    HirExpr, HirExprKind, HirFunction, HirLenSource, HirLocal, HirNewArray, HirNodeId, HirProgram,
    HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId, VectorElem, VectorOp, VectorShape,
};

use axle_codegen_kernel::ir::Context;

use crate::hir_codegen::compile_hir_to_module;

/// The element count of the buffer the fixtures declare.
const BUFFER_ELEMENTS: u64 = 16;
/// The lane count of the vector the fixtures load.
const LANES: u32 = 8;

fn int(value: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(value),
    )
}

/// `let arr = new i32[16]; i32x8.load(arr, 0);` with the call stamped
/// `buffer_len`, and the declaring local carrying `static_buf_count` throughout,
/// so the cases differ in the call's stamp alone.
fn lane_load_ir(buffer_len: HirLenSource) -> String {
    let arr_ty = HirType::HeapOwned(Box::new(HirType::I32));
    let arr_local = LocalId::new(0);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(BUFFER_ELEMENTS.into())),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: ArrayCountCheck::None,
            count_ceiling: Default::default(),
            data_init: DataInit::Unzeroed,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let buffer = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::Local(arr_local),
    );
    let mut effect = CallEffect::default();
    effect.set_buffer_len(buffer_len);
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
                op: VectorOp::Load,
            },
            args: vec![buffer, int(0)],
            callee_span: Span::dummy(),
            effect,
        }),
    );
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: arr_local,
                name: "arr".into(),
                ty: arr_ty.clone(),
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
            id: arr_local,
            name: "arr".into(),
            ty: arr_ty,
            static_buf_count: Some(BUFFER_ELEMENTS),
            ..Default::default()
        }],
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

/// A constant length on the call addresses the lanes through the typed
/// `[N x elem]` source, as an element access would.
#[test]
fn test_lane_load_with_a_stamped_constant_length_uses_the_typed_gep() {
    let ir = lane_load_ir(HirLenSource::Const(BUFFER_ELEMENTS));
    assert!(
        ir.contains("getelementptr inbounds [16 x i32]"),
        "a Const buffer length must GEP through the typed source — IR:\n{ir}",
    );
}

/// The declaring local's count is not consulted: the same local, with the call
/// left at the default, strides flat.
#[test]
fn test_lane_load_without_a_stamp_strides_flat_despite_the_locals_count() {
    let ir = lane_load_ir(HirLenSource::Unknown);
    assert!(
        !ir.contains("getelementptr inbounds [16 x i32]"),
        "the lane access must read the call's stamp, not the local's count — IR:\n{ir}",
    );
}
