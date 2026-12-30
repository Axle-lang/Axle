//! IR tests of the lane `load` / `store` address: the GEP shape is read off the
//! length the call carries, never off the declaring local, and a store names
//! the buffer's own storage, never a copy of it.

use axle_common::{DataInit, Mutability};
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
use axle_hir_core::verdict::{
    ArrayCountCheck, ArrayCountProof, HirAllocStrategy, HirLenSource, SlotClass,
};

use axle_hir::expr::{
    CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr, HirNewArray,
};
use axle_hir::program::{HirField, HirFunction, HirLocal, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;

/// The element count of the buffer the fixtures declare.
const BUFFER_ELEMENTS: u64 = 16;
/// The lane count of the vector the fixtures load.
const LANES: u32 = 8;
/// The value every lane of the stored vector holds.
const STORED_LANE: i128 = 7;
/// The index of the inline array field in the store fixture's struct.
const MEM_FIELD: u32 = 1;

fn int(value: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(value),
    )
}

/// `let arr = new i32[16]; i32x8::load(arr, 0);` with the call stamped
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

/// The buffer a lane store writes into, by the place it is named through.
#[derive(Clone, Copy)]
enum StoreTarget {
    /// `a`, an inline `i32[16]` local.
    InlineLocal,
    /// `s.mem`, the inline `i32[16]` field of a by-value struct local.
    InlineField,
}

/// `i32x8.store(<target>, 0, i32x8::splat(7))` over an inline buffer whose
/// length the call carries as a constant.
fn lane_store_ir(target: StoreTarget) -> String {
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(BUFFER_ELEMENTS),
    };
    let mut hir = HirProgram::new();
    let holder = hir.add_type(HirTypeDef::Struct {
        name: "Holder".into(),
        // `mem` comes second so its address is a GEP of its own, not the
        // struct's address folded.
        fields: vec![
            HirField {
                name: "k".into(),
                ty: HirType::I32,
                span: Span::dummy(),
                visibility: Visibility::Public,
            },
            HirField {
                name: "mem".into(),
                ty: arr_ty.clone(),
                span: Span::dummy(),
                visibility: Visibility::Public,
            },
        ],
        traits: vec![],
        methods: vec![],
        span: Span::dummy(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
    });
    let slot = LocalId::new(0);
    let (slot_name, slot_ty) = match target {
        StoreTarget::InlineLocal => ("a", arr_ty.clone()),
        StoreTarget::InlineField => ("s", HirType::User(holder)),
    };
    let slot_read = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        slot_ty.clone(),
        HirExprKind::Local(slot),
    );
    let buffer = match target {
        StoreTarget::InlineLocal => slot_read,
        StoreTarget::InlineField => HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            arr_ty.clone(),
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(slot_read),
                FieldIndex::new(MEM_FIELD),
                holder,
            )),
        ),
    };
    let shape = VectorShape::new(VectorElem::I32, LANES);
    let splat = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: LANES,
        },
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin {
                shape,
                op: VectorOp::Splat,
            },
            args: vec![int(STORED_LANE)],
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }),
    );
    let mut effect = CallEffect::default();
    effect.set_buffer_len(HirLenSource::Const(BUFFER_ELEMENTS));
    let store = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin {
                shape,
                op: VectorOp::Store,
            },
            args: vec![buffer, int(0), splat],
            callee_span: Span::dummy(),
            effect,
        }),
    );
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: slot,
                name: slot_name.into(),
                ty: slot_ty.clone(),
                init: None,
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::Expression(store), Span::dummy()),
    ];
    let f = HirFunction {
        name: "g".into(),
        return_type: HirType::Unit,
        locals: vec![HirLocal {
            id: slot,
            name: slot_name.into(),
            ty: slot_ty,
            slot_class: SlotClass::Alloca,
            ..Default::default()
        }],
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

/// The lanes land in the local's own slot: the GEP is built on `%a`, and the
/// array is never loaded whole to be spilled into a copy the store would write.
#[test]
fn test_lane_store_into_an_inline_local_addresses_its_slot_not_a_copy() {
    let ir = lane_store_ir(StoreTarget::InlineLocal);
    assert!(
        ir.contains("getelementptr inbounds [16 x i32], ptr %a,"),
        "the store must address the local's slot — IR:\n{ir}",
    );
    assert!(
        !ir.contains("load [16 x i32]"),
        "the buffer must not be copied out before the store — IR:\n{ir}",
    );
}

/// The lanes land in the field inside the struct's own slot: the field is
/// addressed from `%s`, and neither the struct nor the field array is loaded
/// whole to be spilled.
#[test]
fn test_lane_store_into_an_inline_field_addresses_the_parent_slot_not_a_copy() {
    let ir = lane_store_ir(StoreTarget::InlineField);
    assert!(
        ir.contains("%T.Holder, ptr %s, i32 0, i32 1"),
        "the field must be addressed inside the struct's slot — IR:\n{ir}",
    );
    assert!(
        !ir.contains("load [16 x i32]") && !ir.contains("load %T.Holder"),
        "neither the field nor the struct may be copied out before the store — IR:\n{ir}",
    );
}
