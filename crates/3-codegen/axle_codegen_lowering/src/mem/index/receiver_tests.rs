//! Unit tests of the `receiver` module.

use axle_common::{DataInit, Mutability};
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
use axle_hir_core::verdict::{
    AccessBytes, ArrayCountCheck, ArrayCountProof, HirAllocStrategy, HirLenSource, RangeSignedness,
    SlotClass,
};

use axle_hir::expr::{
    HirArithBinary, HirArrayLen, HirAssignExpr, HirExpr, HirExprKind, HirFieldExpr, HirLValue,
    HirNewArray, HirRangeBinary,
};
use axle_hir::program::{HirField, HirFunction, HirLocal, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{FillByte, HirArrayFillStmt, HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::test_support::{compile_errors, defining_line};

/// Elements the fill fixtures cover.
const FILL_LEN: i128 = 4;
/// The byte the fill fixtures write; its value is not under test.
const FILL_BYTE_VALUE: u8 = 0;
/// The value the store fixtures write through the resolved base.
const STORED_VALUE: i128 = 7;
/// The second field of the fixture structs, the one written to: field 0 is
/// the identity access and carries no GEP.
const STORED_FIELD: FieldIndex = FieldIndex::new(1);

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn param(id: u32, name: &str, ty: HirType) -> HirParameter {
    HirParameter {
        id: ParamId::new(id),
        name: name.into(),
        ty,
        ..Default::default()
    }
}

fn param_ref(id: u32, ty: HirType) -> HirExpr {
    expr(ty, HirExprKind::Param(ParamId::new(id)))
}

fn heap_i32() -> HirType {
    HirType::HeapOwned(Box::new(HirType::I32))
}

fn dynamic_i32_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

fn static_i32_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(FILL_LEN as u64),
    }
}

fn struct_def(name: &str, fields: Vec<(&str, HirType)>) -> HirTypeDef {
    HirTypeDef::Struct {
        name: name.into(),
        fields: fields
            .into_iter()
            .map(|(field_name, ty)| HirField {
                name: field_name.into(),
                ty,
                span: Span::dummy(),
                visibility: Visibility::Public,
            })
            .collect(),
        traits: vec![],
        methods: vec![],
        span: Span::dummy(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
    }
}

/// Pushes `fn f(params) : return_type { body }`.
fn push_function(
    hir: &mut HirProgram,
    params: Vec<HirParameter>,
    body: Vec<HirStmt>,
    return_type: HirType,
) {
    hir.push_function(HirFunction {
        name: "f".into(),
        params,
        return_type,
        body: HirBlock::new(body, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    });
}

fn statement(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, Span::dummy())
}

/// `fill(dst, 0..FILL_LEN)`: a statement whose only receiver is `dst`, which
/// the bulk lowerer resolves through the index receiver door.
fn fill_of(dst: HirExpr) -> HirStmt {
    let bound = |value: i128| Box::new(expr(HirType::I64, HirExprKind::IntLiteral(value)));
    statement(HirStmtKind::ArrayFill(HirArrayFillStmt {
        dst,
        elem_ty: HirType::I32,
        range: HirRangeBinary {
            inclusive: false,
            lo: bound(0),
            hi: bound(FILL_LEN),
            signedness: RangeSignedness::default(),
        },
        value: expr(HirType::I32, HirExprKind::IntLiteral(0)),
        fill_byte: FillByte::Const(FILL_BYTE_VALUE),
    }))
}

/// `fn f(params) { fill(dst) }`.
fn fill_program(params: Vec<HirParameter>, dst: HirExpr) -> HirProgram {
    let mut hir = HirProgram::new();
    push_function(&mut hir, params, vec![fill_of(dst)], HirType::Unit);
    hir
}

/// `receiver.length`, an `i64`, stamped as a header read.
fn length_of(receiver: HirExpr) -> HirExpr {
    expr(
        HirType::I64,
        HirExprKind::ArrayLen(HirArrayLen {
            receiver: Box::new(receiver),
            len_source: HirLenSource::Header,
        }),
    )
}

fn sum_of(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(
        HirType::I64,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            exactness: Default::default(),
        }),
    )
}

/// `fn f(params) : i64 { return value; }`.
fn returning_i64(params: Vec<HirParameter>, value: HirExpr) -> HirProgram {
    let mut hir = HirProgram::new();
    push_function(
        &mut hir,
        params,
        vec![statement(HirStmtKind::Return(Some(value)))],
        HirType::I64,
    );
    hir
}

/// `receiver.<STORED_FIELD> = STORED_VALUE;` as an expression.
fn store_into_field(receiver: HirExpr, origin: axle_hir_core::ids::TypeId) -> HirExpr {
    expr(
        HirType::I32,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Field {
                receiver: Box::new(receiver),
                index: STORED_FIELD,
                origin,
                bytes: AccessBytes::default(),
            },
            value: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(STORED_VALUE))),
        }),
    )
}

fn compile_ir(hir: &HirProgram) -> String {
    let ctx = Context::new();
    let module = compile_hir_to_module(hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

fn internal_messages(errors: &[CodegenError]) -> Vec<&str> {
    errors
        .iter()
        .filter_map(|e| match e {
            CodegenError::Internal { message } => Some(message.as_str()),
            _ => None,
        })
        .collect()
}

/// The `load` instructions that define a heap-buffer pointer.
fn heap_pointer_loads(ir: &str) -> usize {
    ir.lines()
        .filter(|l| {
            l.trim_start()
                .starts_with(&format!("%{}", labels::LL_HEAP_PTR_LOAD))
                && l.contains("= load")
        })
        .count()
}

/// A parameter whose slot holds the buffer's address is loaded once to get
/// the address the GEP is taken from.
#[test]
fn test_receiver_base_ptr_spilled_param_loads_the_buffer_pointer_from_its_slot() {
    let hir = fill_program(vec![param(0, "buf", heap_i32())], param_ref(0, heap_i32()));
    let ir = compile_ir(&hir);
    assert_eq!(heap_pointer_loads(&ir), 1, "IR was:\n{ir}");
}

/// A parameter kept in a register already is the buffer address: nothing is
/// loaded.
#[test]
fn test_receiver_base_ptr_direct_param_is_the_buffer_pointer_itself() {
    let direct = HirParameter {
        slot_class: SlotClass::Direct,
        ..param(0, "buf", heap_i32())
    };
    let ir = compile_ir(&fill_program(vec![direct], param_ref(0, heap_i32())));
    assert_eq!(heap_pointer_loads(&ir), 0, "IR was:\n{ir}");
    assert!(
        ir.contains("llvm.memset"),
        "the fill must still address the buffer — IR was:\n{ir}",
    );
}

/// A register-held scalar is not an address, and is refused with the message
/// that names the type it was handed.
#[test]
fn test_receiver_base_ptr_direct_param_that_is_not_a_pointer_is_refused() {
    let direct = HirParameter {
        slot_class: SlotClass::Direct,
        ..param(0, "n", HirType::I32)
    };
    let errors = compile_errors(&fill_program(vec![direct], param_ref(0, HirType::I32)));
    let expected = msg::index_receiver_not_indexable(&HirType::I32);
    assert!(
        internal_messages(&errors).contains(&expected.as_str()),
        "expected the non-indexable refusal, got: {errors:?}",
    );
}

/// A static `T[N]` parameter crosses the ABI as a pointer to its storage, and that
/// storage is its slot: an index addresses it with no pointer to load first.
#[test]
fn test_receiver_base_ptr_static_array_param_indexes_the_callers_storage() {
    let hir = fill_program(
        vec![param(0, "buf", static_i32_array())],
        param_ref(0, static_i32_array()),
    );
    let ir = compile_ir(&hir);
    assert_eq!(heap_pointer_loads(&ir), 0, "IR was:\n{ir}");
}

/// Two reads of one parameter in one block share a single pointer load.
#[test]
fn test_receiver_base_ptr_repeated_param_in_one_block_loads_once() {
    let arr = || param_ref(0, dynamic_i32_array());
    let hir = returning_i64(
        vec![param(0, "a", dynamic_i32_array())],
        sum_of(length_of(arr()), length_of(arr())),
    );
    let ir = compile_ir(&hir);
    assert_eq!(heap_pointer_loads(&ir), 1, "IR was:\n{ir}");
}

/// A parameter and a local that happen to carry the same numeric id are two
/// bindings: the cache key names the kind of slot, not just the number, so the
/// local read leaves nothing the parameter read could take for its own.
#[test]
fn test_receiver_base_ptr_param_and_local_with_one_id_do_not_share_a_cached_load() {
    let local = LocalId::new(0);
    let buffer_ty = heap_i32();
    let allocation = expr(
        buffer_ty.clone(),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(FILL_LEN))),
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
    let declare = statement(HirStmtKind::VariableDecl(HirVariableDecl {
        local,
        name: "b".into(),
        ty: buffer_ty.clone(),
        init: Some(allocation),
        mutability: Mutability::Mutable,
    }));
    let total = sum_of(
        length_of(expr(buffer_ty.clone(), HirExprKind::Local(local))),
        length_of(param_ref(0, dynamic_i32_array())),
    );
    let mut hir = HirProgram::new();
    hir.push_function(HirFunction {
        name: "f".into(),
        params: vec![param(0, "a", dynamic_i32_array())],
        return_type: HirType::I64,
        locals: vec![HirLocal {
            id: local,
            name: "b".into(),
            ty: buffer_ty,
            ..Default::default()
        }],
        body: HirBlock::new(
            vec![declare, statement(HirStmtKind::Return(Some(total)))],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    let ir = compile_ir(&hir);
    let reads_param_slot = ir.lines().any(|l| {
        l.trim_start()
            .starts_with(&format!("%{}", labels::LL_HEAP_PTR_LOAD))
            && l.contains("= load ptr, ptr %a,")
    });
    assert!(
        reads_param_slot,
        "the parameter's own pointer must be loaded from its slot — IR was:\n{ir}",
    );
}

/// An inline array value that is no binding is spilled to a named temporary
/// so it has an address to index.
#[test]
fn test_receiver_base_ptr_array_value_receiver_is_spilled_to_a_temporary() {
    let elements = (1..=FILL_LEN)
        .map(|value| expr(HirType::I32, HirExprKind::IntLiteral(value)))
        .collect();
    let literal = expr(static_i32_array(), HirExprKind::ArrayInit(elements));
    let ir = compile_ir(&fill_program(vec![], literal));
    let spill = defining_line(&ir, labels::LL_ARR_TMP);
    assert!(
        spill.contains("alloca"),
        "the array value must live in an entry-block slot — line: {spill}",
    );
}

/// `(*p).f = v` stores into the bytes `p` names: the base is the dereferenced
/// pointer itself, so no copy of the pointee is made to be written instead.
#[test]
fn test_place_base_ptr_deref_receiver_stores_through_the_pointee_not_a_copy() {
    let mut hir = HirProgram::new();
    let point = hir.add_type(struct_def(
        "Point",
        vec![("x", HirType::I32), ("y", HirType::I32)],
    ));
    let pointer_ty = HirType::Ptr(Some(Box::new(HirType::User(point))));
    let pointee = expr(
        HirType::User(point),
        HirExprKind::Deref(Box::new(param_ref(0, pointer_ty.clone()))),
    );
    push_function(
        &mut hir,
        vec![param(0, "p", pointer_ty)],
        vec![statement(HirStmtKind::Expression(store_into_field(
            pointee, point,
        )))],
        HirType::Unit,
    );
    let ir = compile_ir(&hir);
    assert!(
        ir.contains(&format!("store i32 {STORED_VALUE}")),
        "the value must be stored — IR was:\n{ir}",
    );
    assert!(
        !ir.contains(labels::LL_LV_RECV_TMP),
        "the store must not land in a spilled copy — IR was:\n{ir}",
    );
}

/// `o.link.f = v` where `link` holds a pointer: the receiver is lowered to the
/// pointer it holds and the store goes through it, rather than into the slot
/// that holds the pointer.
#[test]
fn test_place_base_ptr_pointer_field_receiver_is_read_and_stored_through() {
    let mut hir = HirProgram::new();
    let inner = hir.add_type(struct_def(
        "Inner",
        vec![("y", HirType::I32), ("x", HirType::I32)],
    ));
    let link_ty = HirType::HeapOwned(Box::new(HirType::User(inner)));
    let outer = hir.add_type(struct_def(
        "Outer",
        vec![("a", HirType::I32), ("link", link_ty.clone())],
    ));
    let outer_ptr = HirType::Ptr(Some(Box::new(HirType::User(outer))));
    let link = expr(
        link_ty,
        HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(param_ref(0, outer_ptr.clone())),
            index: STORED_FIELD,
            origin: outer,
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }),
    );
    push_function(
        &mut hir,
        vec![param(0, "o", outer_ptr)],
        vec![statement(HirStmtKind::Expression(store_into_field(
            link, inner,
        )))],
        HirType::Unit,
    );
    let ir = compile_ir(&hir);
    assert!(
        ir.contains(&format!("%{} = load ptr", labels::LL_FIELD_LOAD)),
        "the pointer held by the field must be read before the store — IR was:\n{ir}",
    );
    assert!(
        !ir.contains(labels::LL_LV_RECV_TMP),
        "the store must not land in a spilled copy — IR was:\n{ir}",
    );
}
