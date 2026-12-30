//! Unit tests of the `field` module.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    AccessBytes, FieldReceiverStorage, HirLenSource, IndexSignedness, LoadAbiAttrs,
};

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr, HirIndexExpr};
use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::test_support::{compile_errors, defining_line};

/// The logical slot the fixtures read. Slot 0 is the identity access and
/// carries no GEP, so the read goes through the second field.
const READ_FIELD: FieldIndex = FieldIndex::new(1);
/// A field index past every field the fixture struct declares.
const UNDECLARED_FIELD: FieldIndex = FieldIndex::new(9);
/// A type id past every type a fixture registers.
const UNREGISTERED_TYPE: TypeId = TypeId::new(4096);
/// The element the inline-element fixture reads.
const ELEMENT: u32 = 2;

/// How the projection is spelled: `p.value` or `p?.value`.
#[derive(Clone, Copy)]
enum Projection {
    Eager,
    Safe,
}

/// What the receiver expression evaluates to.
#[derive(Clone, Copy)]
enum ReceiverShape {
    Pointer,
    Integer,
}

/// Which type the access names as the declaring one.
#[derive(Clone, Copy)]
enum Origin {
    Registered,
    Unregistered,
}

/// The pointee class sema stamped for `!dereferenceable`.
#[derive(Clone, Copy)]
enum PointeeStamp {
    Absent,
    Registered,
    Unregistered,
}

/// One field access and every stamp sema left on it.
struct FieldAccess {
    projection: Projection,
    receiver: ReceiverShape,
    origin: Origin,
    field_ty: HirType,
    index: FieldIndex,
    bytes: AccessBytes,
    nonnull: bool,
    pointee: PointeeStamp,
}

fn eager_read(field_ty: HirType) -> FieldAccess {
    FieldAccess {
        projection: Projection::Eager,
        receiver: ReceiverShape::Pointer,
        origin: Origin::Registered,
        field_ty,
        index: READ_FIELD,
        bytes: AccessBytes::Declared,
        nonnull: false,
        pointee: PointeeStamp::Absent,
    }
}

fn safe_read(field_ty: HirType) -> FieldAccess {
    FieldAccess {
        projection: Projection::Safe,
        ..eager_read(field_ty)
    }
}

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn field_decl(name: &str, ty: HirType) -> HirField {
    HirField {
        name: name.into(),
        ty,
        span: Span::dummy(),
        visibility: Visibility::Public,
    }
}

fn struct_def(name: &str, fields: Vec<HirField>) -> HirTypeDef {
    HirTypeDef::Struct {
        name: name.into(),
        fields,
        traits: vec![],
        methods: vec![],
        span: Span::dummy(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
    }
}

/// Pushes `fn f(params) : <type of result> { return result; }`.
fn returning(hir: &mut HirProgram, params: Vec<HirParameter>, result: HirExpr) {
    hir.push_function(HirFunction {
        name: "f".into(),
        params,
        return_type: result.ty.clone(),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(result)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
}

impl FieldAccess {
    /// `fn f(p : *Holder) : <result> { return <access>; }` over
    /// `struct Holder { pad : i32, value : <field_ty> }`.
    fn program(&self) -> HirProgram {
        let mut hir = HirProgram::new();
        let holder = hir.add_type(struct_def(
            "Holder",
            vec![
                field_decl("pad", HirType::I32),
                field_decl("value", self.field_ty.clone()),
            ],
        ));
        let pointer_ty = HirType::Ptr(Some(Box::new(HirType::User(holder))));
        let receiver = match self.receiver {
            ReceiverShape::Pointer => expr(pointer_ty.clone(), HirExprKind::Param(ParamId::new(0))),
            ReceiverShape::Integer => expr(HirType::I32, HirExprKind::IntLiteral(0)),
        };
        let origin = match self.origin {
            Origin::Registered => holder,
            Origin::Unregistered => UNREGISTERED_TYPE,
        };
        let dereferenceable = match self.pointee {
            PointeeStamp::Absent => None,
            PointeeStamp::Registered => Some(holder),
            PointeeStamp::Unregistered => Some(UNREGISTERED_TYPE),
        };
        let payload = HirFieldExpr {
            receiver: Box::new(receiver),
            index: self.index,
            origin,
            load_attrs: LoadAbiAttrs {
                nonnull: self.nonnull,
                dereferenceable,
            },
            bytes: self.bytes,
            receiver_storage: Default::default(),
        };
        let access = match self.projection {
            Projection::Eager => expr(self.field_ty.clone(), HirExprKind::Field(payload)),
            Projection::Safe => expr(
                HirType::Nullable(Box::new(self.field_ty.clone())),
                HirExprKind::SafeField(payload),
            ),
        };
        let param = HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: pointer_ty,
            ..Default::default()
        };
        returning(&mut hir, vec![param], access);
        hir
    }

    fn ir(&self) -> String {
        compile_ir(&self.program())
    }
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

/// The offset of the first line of `ir` satisfying `matches`.
fn first_line_where(ir: &str, matches: impl Fn(&str) -> bool) -> usize {
    ir.lines()
        .position(matches)
        .unwrap_or_else(|| panic!("no line matches — IR:\n{ir}"))
}

fn heap_i32() -> HirType {
    HirType::HeapOwned(Box::new(HirType::I32))
}

/// `fn f(points : Point[]) : i32 { return points[ELEMENT].y; }` over
/// `struct Point { x : i32, y : i32 }`.
fn inline_element_program() -> HirProgram {
    let mut hir = HirProgram::new();
    let point = hir.add_type(struct_def(
        "Point",
        vec![field_decl("x", HirType::I32), field_decl("y", HirType::I32)],
    ));
    let points_ty = HirType::Array {
        elem: Box::new(HirType::User(point)),
        size: ArraySize::Dynamic,
    };
    let element = expr(
        HirType::User(point),
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(expr(points_ty.clone(), HirExprKind::Param(ParamId::new(0)))),
            idx: Box::new(expr(
                HirType::I32,
                HirExprKind::IntLiteral(i128::from(ELEMENT)),
            )),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::synthesised_in_bounds(),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    let read = expr(
        HirType::I32,
        HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(element),
            index: READ_FIELD,
            origin: point,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
            receiver_storage: FieldReceiverStorage::InlineArrayElement,
        }),
    );
    let param = HirParameter {
        id: ParamId::new(0),
        name: "points".into(),
        ty: points_ty,
        ..Default::default()
    };
    returning(&mut hir, vec![param], read);
    hir
}

/// A load whose address holds the declared type may be told the pointer it
/// reads is non-null: the stamp is transcribed onto the load.
#[test]
fn test_field_declared_bytes_with_nonnull_stamp_mark_the_loaded_pointer_nonnull() {
    let ir = FieldAccess {
        nonnull: true,
        ..eager_read(heap_i32())
    }
    .ir();
    let load = defining_line(&ir, labels::LL_FIELD_LOAD);
    assert!(
        load.contains("!nonnull"),
        "a declared pointer field with the stamp must load as non-null — IR:\n{ir}",
    );
}

/// A raw-pointer access may read the bytes under another type, so the claim
/// that the pointer read out of them is non-null is withheld.
#[test]
fn test_field_reinterpreted_bytes_withhold_the_nonnull_claim() {
    let ir = FieldAccess {
        nonnull: true,
        bytes: AccessBytes::Reinterpreted,
        ..eager_read(heap_i32())
    }
    .ir();
    let load = defining_line(&ir, labels::LL_FIELD_LOAD);
    assert!(
        !load.contains("!nonnull"),
        "a reinterpreted access must not claim non-null — IR:\n{ir}",
    );
}

/// A declared access is told which alias class it reads.
#[test]
fn test_field_declared_bytes_tag_the_load_for_alias_analysis() {
    let ir = eager_read(HirType::I32).ir();
    let load = defining_line(&ir, labels::LL_FIELD_LOAD);
    assert!(
        load.contains("!tbaa"),
        "a declared field load must carry an alias tag — IR:\n{ir}",
    );
}

/// A raw-pointer access states nothing about the bytes, so it must not carry
/// an alias tag that would let a typed store be forwarded over it.
#[test]
fn test_field_reinterpreted_bytes_leave_the_load_untagged() {
    let ir = FieldAccess {
        bytes: AccessBytes::Reinterpreted,
        ..eager_read(HirType::I32)
    }
    .ir();
    let load = defining_line(&ir, labels::LL_FIELD_LOAD);
    assert!(
        !load.contains("!tbaa"),
        "a reinterpreted field load must not carry an alias tag — IR:\n{ir}",
    );
}

/// The pointee class sema named supplies the dereferenceable size, read off
/// the layout rather than carried on the stamp.
#[test]
fn test_field_pointee_stamp_attaches_dereferenceable_to_the_loaded_pointer() {
    let ir = FieldAccess {
        pointee: PointeeStamp::Registered,
        ..eager_read(heap_i32())
    }
    .ir();
    let load = defining_line(&ir, labels::LL_FIELD_LOAD);
    assert!(
        load.contains("!dereferenceable"),
        "a resolvable pointee must bound the loaded pointer — IR:\n{ir}",
    );
}

/// A pointee whose layout does not resolve costs the hint, not the build:
/// the field read still lowers and carries no `!dereferenceable`.
#[test]
fn test_field_unresolvable_pointee_skips_the_hint_and_still_compiles() {
    let ir = FieldAccess {
        pointee: PointeeStamp::Unregistered,
        ..eager_read(heap_i32())
    }
    .ir();
    assert!(
        !ir.contains("!dereferenceable"),
        "an unresolvable pointee must attach nothing — IR:\n{ir}",
    );
}

/// An access naming a declaring type the program never registered is a
/// typed internal error carrying that id, not a panic.
#[test]
fn test_field_unregistered_origin_is_refused_by_naming_the_layout() {
    let hir = FieldAccess {
        origin: Origin::Unregistered,
        ..eager_read(HirType::I32)
    }
    .program();
    let errors = compile_errors(&hir);
    let expected = msg::struct_layout_missing(UNREGISTERED_TYPE);
    assert!(
        internal_messages(&errors).contains(&expected.as_str()),
        "expected the missing-layout refusal, got: {errors:?}",
    );
}

/// `arr[i].f` over a struct stored inline is addressed in the array's own
/// storage: the field GEP hangs off the element GEP, and the element is
/// never loaded whole.
#[test]
fn test_field_inline_struct_element_is_addressed_in_array_storage() {
    let ir = compile_ir(&inline_element_program());
    let field_addr = defining_line(&ir, "f.1");
    assert!(
        field_addr.contains("ptr %idx,"),
        "the field GEP must be taken off the element address — IR:\n{ir}",
    );
    assert!(
        !ir.contains("load %T.Point"),
        "the element must not be loaded whole to read one member — IR:\n{ir}",
    );
    assert!(
        !ir.contains(labels::LL_RECV_TMP),
        "the element must not be spilled to a temporary — IR:\n{ir}",
    );
}

/// The element address a read routes through the place path is labelled as a
/// read's, not as the write path's `lv.idx`.
#[test]
fn test_field_inline_struct_element_index_gep_is_labelled_as_a_read() {
    let ir = compile_ir(&inline_element_program());
    let element_addr = defining_line(&ir, labels::LL_INDEX_GEP);
    assert!(
        element_addr.contains("getelementptr"),
        "the element address is a GEP — IR:\n{ir}",
    );
    assert!(
        !ir.contains(labels::LL_LV_IDX),
        "a read must not wear the write path's label — IR:\n{ir}",
    );
}

/// `p?.f` zeroes the result slot before the null test, so the null path
/// reaches the join with the pointer payload's null answer.
#[test]
fn test_safe_field_pointer_payload_zeroes_the_slot_before_the_null_test() {
    let ir = safe_read(HirType::Ptr(Some(Box::new(HirType::I32)))).ir();
    let zeroing = first_line_where(&ir, |l| {
        l.contains("store ptr null") && l.contains("%safe.slot")
    });
    let branch = first_line_where(&ir, |l| l.contains("br i1"));
    assert!(
        zeroing < branch,
        "the slot must be zeroed ahead of the guard's branch — IR:\n{ir}",
    );
    assert!(
        !ir.contains("insertvalue"),
        "a pointer payload is the pointer itself, never a tagged pair — IR:\n{ir}",
    );
}

/// A value payload's null answer is the all-zero tagged pair, `present = false`.
#[test]
fn test_safe_field_value_payload_zeroes_the_tagged_pair_before_the_null_test() {
    let ir = safe_read(HirType::I32).ir();
    let zeroing = first_line_where(&ir, |l| {
        l.contains("store") && l.contains("zeroinitializer") && l.contains("%safe.slot")
    });
    let branch = first_line_where(&ir, |l| l.contains("br i1"));
    assert!(
        zeroing < branch,
        "the tagged slot must be zeroed ahead of the guard's branch — IR:\n{ir}",
    );
}

/// The null test branches on `is_null`, so the weights are the flipped
/// non-null profile: the non-null edge is the hot one.
#[test]
fn test_safe_field_null_test_weights_the_non_null_edge_hot() {
    let ir = safe_read(HirType::I32).ir();
    let branch = ir
        .lines()
        .find(|l| l.contains("br i1") && l.contains("!prof"))
        .unwrap_or_else(|| panic!("the null test carries a profile — IR:\n{ir}"));
    assert!(
        branch.contains("%safe.isnull"),
        "the weighted branch is the null test — line: {branch}",
    );
    assert!(
        ir.contains("i32 1, i32 256"),
        "the null edge must weigh 1 against 256 — IR:\n{ir}",
    );
    assert!(
        !ir.contains("i32 256, i32 1"),
        "the weights must not be the unflipped profile — IR:\n{ir}",
    );
}

/// A field index the declaring struct does not have is the sema/codegen
/// drift the safe path reports by name, instead of loading an arbitrary slot.
#[test]
fn test_safe_field_undeclared_index_is_refused_with_a_typed_error() {
    let hir = FieldAccess {
        index: UNDECLARED_FIELD,
        ..safe_read(HirType::I32)
    }
    .program();
    let errors = compile_errors(&hir);
    let messages = internal_messages(&errors);
    assert!(
        messages.iter().any(|m| m.contains("declares no such field")
            && m.contains(&format!("index {UNDECLARED_FIELD}"))),
        "expected the unknown-field refusal, got: {errors:?}",
    );
}

/// A receiver that lowers to an integer has no address to null-test, and is
/// refused rather than reinterpreted as a pointer.
#[test]
fn test_safe_field_integer_receiver_is_refused_as_not_a_pointer() {
    let hir = FieldAccess {
        receiver: ReceiverShape::Integer,
        ..safe_read(HirType::I32)
    }
    .program();
    let errors = compile_errors(&hir);
    assert!(
        internal_messages(&errors)
            .iter()
            .any(|m| m.contains("expects a pointer receiver")),
        "expected the non-pointer receiver refusal, got: {errors:?}",
    );
}
