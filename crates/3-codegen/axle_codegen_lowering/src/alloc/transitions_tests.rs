//! Unit tests of the `transitions` module.

use axle_common::abi::symbol;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirFunctionKind, PointerNullability};

use axle_hir::expr::{HirExpr, HirExprKind, HirTryUnwrap};
use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::test_support::{block_text, compile_errors, defining_line, function_body, position_of};

/// Name of the function every fixture runs the transition in.
const PROBE: &str = "probe";
/// The destructor's name as the module spells it.
const DTOR: &str = "Cell::__dtor";
/// Node id of the transition expression.
const OUTER_NODE: u32 = 1;
/// Node id of the operand the transition consumes.
const OPERAND_NODE: u32 = 2;
/// A literal standing where sema guarantees a pointer.
const NOT_A_POINTER: i128 = 7;

fn sp() -> Span {
    Span::dummy()
}

/// The body of `probe` in the module compiled from `hir`, after verifying it.
fn probe_body(hir: &HirProgram) -> String {
    let ctx = Context::new();
    let module = compile_hir_to_module(hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    function_body(&module.ir_text(), PROBE)
}

/// The first line holding `needle`.
fn line_holding<'a>(text: &'a str, needle: &str) -> &'a str {
    text.lines()
        .find(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no line holds `{needle}` — text:\n{text}"))
}

/// The constant byte count the call to `@callee` passes as its first argument.
fn requested_bytes(body: &str, callee: &str) -> u64 {
    let marker = format!("@{callee}(i64 ");
    let digits_at = position_of(body, &marker) + marker.len();
    let digits: String = body[digits_at..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits
        .parse()
        .unwrap_or_else(|_| panic!("`{marker}` is not followed by a constant — body:\n{body}"))
}

/// Whether any error carries the text of `needle`.
fn refused_with(errors: &[CodegenError], needle: &str) -> bool {
    errors.iter().any(|e| e.to_string().contains(needle))
}

fn add_cell_class(hir: &mut HirProgram) -> TypeId {
    hir.add_type(HirTypeDef::Class {
        name: "Cell".into(),
        base: None,
        traits: vec![],
        fields: vec![HirField {
            name: "n".into(),
            ty: HirType::I32,
            span: sp(),
            visibility: Visibility::Public,
        }],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: sp(),
        facts: Default::default(),
    })
}

/// `Cell::__dtor(self)`, which a weak release must never run.
fn cell_destructor(cell: TypeId) -> HirFunction {
    HirFunction {
        name: DTOR.into(),
        kind: HirFunctionKind::Destructor {
            class: cell,
            self_param: ParamId::new(0),
        },
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::Ptr(None),
            ..Default::default()
        }],
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    }
}

fn owned(cell: TypeId) -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(cell)))
}

fn shared(cell: TypeId) -> HirType {
    HirType::HeapShared(Box::new(HirType::User(cell)))
}

fn weak(cell: TypeId) -> HirType {
    HirType::HeapWeak(Box::new(HirType::User(cell)))
}

fn nullable_owned(cell: TypeId) -> HirType {
    HirType::Nullable(Box::new(owned(cell)))
}

fn nullable_shared(cell: TypeId) -> HirType {
    HirType::Nullable(Box::new(shared(cell)))
}

fn node(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(id), sp(), ty, kind)
}

/// `fn probe(p : operand_ty) { <what outer makes of p> }`, added to `hir`.
fn with_probe(
    mut hir: HirProgram,
    operand_ty: HirType,
    outer: impl FnOnce(HirExpr) -> HirExpr,
) -> HirProgram {
    let operand = node(
        OPERAND_NODE,
        operand_ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    hir.push_function(HirFunction {
        name: PROBE.into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: operand_ty,
            ..Default::default()
        }],
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(outer(operand)), sp())],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    hir
}

/// `fn probe() { <wrap of an i32 literal> }`: a transition over an operand
/// sema would never let be anything but a pointer.
fn non_pointer_program(wrap: fn(Box<HirExpr>) -> HirExprKind, result_ty: HirType) -> HirProgram {
    let operand = node(
        OPERAND_NODE,
        HirType::I32,
        HirExprKind::IntLiteral(NOT_A_POINTER),
    );
    let mut hir = HirProgram::new();
    hir.push_function(HirFunction {
        name: PROBE.into(),
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(node(OUTER_NODE, result_ty, wrap(Box::new(operand)))),
                sp(),
            )],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    hir
}

/// `share p` over an owned `Cell`.
fn share_program() -> HirProgram {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    with_probe(hir, owned(cell), |operand| {
        node(
            OUTER_NODE,
            shared(cell),
            HirExprKind::ShareOwned(Box::new(operand)),
        )
    })
}

/// `unshare p` over a shared `Cell`, with the class thread-confined when
/// asked.
fn unwrap_program(nullability: PointerNullability, thread_confined: bool) -> HirProgram {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    if thread_confined {
        hir.thread_local_shared_classes.insert(cell);
    }
    with_probe(hir, shared(cell), |operand| {
        node(
            OUTER_NODE,
            nullable_owned(cell),
            HirExprKind::TryUnwrapShared(Box::new(HirTryUnwrap {
                inner: Box::new(operand),
                nullability,
            })),
        )
    })
}

/// A weak-reference transition over `Cell`, which has a destructor.
fn weak_program(
    operand_of: fn(TypeId) -> HirType,
    result_of: fn(TypeId) -> HirType,
    wrap: fn(Box<HirExpr>) -> HirExprKind,
) -> HirProgram {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    hir.push_function(cell_destructor(cell));
    with_probe(hir, operand_of(cell), |operand| {
        node(OUTER_NODE, result_of(cell), wrap(Box::new(operand)))
    })
}

fn unwrap_body(nullability: PointerNullability, thread_confined: bool) -> String {
    probe_body(&unwrap_program(nullability, thread_confined))
}

/// The copy is sized by the static type, bracketed by the new allocation
/// before it and the old buffer's release after it.
#[test]
fn test_emit_share_owned_allocates_copies_then_frees_the_source() {
    let body = probe_body(&share_program());
    let size = requested_bytes(&body, symbol::SHARED_ALLOC);
    let alloc_at = position_of(&body, &format!("@{}(", symbol::SHARED_ALLOC));
    let copy = line_holding(&body, "@llvm.memcpy");
    let copy_at = position_of(&body, copy);
    let free_at = position_of(&body, &format!("@{}(", symbol::FREE));
    assert!(
        alloc_at < copy_at && copy_at < free_at,
        "allocate, copy, then release the source — body:\n{body}"
    );
    assert!(
        copy.contains(&format!("i64 {size}")),
        "the copy is as wide as the allocation — line: {copy}"
    );
    assert!(
        !body.contains(&format!("@{}(", symbol::MALLOC)),
        "the new slot comes from the refcounted allocator — body:\n{body}"
    );
}

/// Sema guarantees a class payload; anything else is a typed internal
/// error, never a layout guess.
#[test]
fn test_emit_share_owned_non_class_payload_is_refused_with_a_typed_error() {
    let hir = with_probe(HirProgram::new(), HirType::Ptr(None), |operand| {
        node(
            OUTER_NODE,
            HirType::HeapShared(Box::new(HirType::I32)),
            HirExprKind::ShareOwned(Box::new(operand)),
        )
    });
    let errors = compile_errors(&hir);
    assert!(
        refused_with(&errors, msg::SHARED_TRANSITION_NON_CLASS_LEAKED_PAST_SEMA),
        "got: {errors:?}"
    );
}

/// The unique arm: acquire fence first (pairing with every earlier release),
/// then the fresh owner, the payload copy and the release of the shared block.
#[test]
fn test_emit_try_unwrap_atomic_unique_arm_fences_then_copies_then_releases_the_block() {
    let body = unwrap_body(PointerNullability::NonNull, false);
    let unique = block_text(&body, labels::LL_TRY_UNWRAP_UNIQUE_BB);
    assert!(
        unique.contains("fence acquire"),
        "the unique arm opens with the acquire fence — unique block:\n{unique}"
    );
    let fence_at = position_of(&body, "fence acquire");
    let owner_at = position_of(&body, &format!("@{}(", symbol::MALLOC));
    let copy_at = position_of(&body, "@llvm.memcpy");
    let release_at = position_of(&body, &format!("@{}(", symbol::SHARED_FREE));
    assert!(
        fence_at < owner_at && owner_at < copy_at && copy_at < release_at,
        "fence, new owner, copy, release the shared block — body:\n{body}"
    );
}

/// The fresh owner holds a copy of the whole static type.
#[test]
fn test_emit_try_unwrap_copies_as_many_bytes_as_the_new_owner_allocates() {
    let body = unwrap_body(PointerNullability::NonNull, false);
    let size = requested_bytes(&body, symbol::MALLOC);
    let copy = line_holding(&body, "@llvm.memcpy");
    assert!(
        copy.contains(&format!("i64 {size}")),
        "the copy is as wide as the new allocation — line: {copy}"
    );
}

/// A class proven thread-confined needs no atomic and no fence.
#[test]
fn test_emit_try_unwrap_plain_class_uses_neither_atomics_nor_fence() {
    let body = unwrap_body(PointerNullability::NonNull, true);
    assert!(
        !body.contains("atomicrmw") && !body.contains("fence"),
        "a thread-confined handle synchronises with nobody — body:\n{body}"
    );
    assert!(
        body.contains("= sub "),
        "the count is still decremented — body:\n{body}"
    );
}

/// The decrement was this handle's release: the contended arm only yields
/// `null`, with no restore-increment, no call and no release.
#[test]
fn test_emit_try_unwrap_contended_arm_yields_null_without_touching_the_count() {
    let body = unwrap_body(PointerNullability::NonNull, false);
    let contended = block_text(&body, labels::LL_TRY_UNWRAP_SHARED_BB);
    assert!(
        !contended.contains("call ") && !contended.contains("atomicrmw"),
        "the contended arm does nothing — contended block:\n{contended}"
    );
    assert!(
        !body.contains("atomicrmw add"),
        "the surviving holders own the object; nothing is restored — body:\n{body}"
    );
    let result = defining_line(&body, labels::LL_TRY_UNWRAP_RESULT);
    assert!(
        result.contains(&format!("[ null, %{} ]", labels::LL_TRY_UNWRAP_SHARED_BB)),
        "null reaches the result from the contended arm — line: {result}"
    );
}

/// A possibly-null handle is tested before the decrement and the null edge
/// answers "not last".
#[test]
fn test_emit_try_unwrap_maybe_null_handle_is_guarded_and_joined_by_a_phi() {
    let body = unwrap_body(PointerNullability::MaybeNull, false);
    assert!(
        body.contains(labels::LL_REFCOUNT_DEC_NULL_CMP),
        "a nullable handle is tested against null — body:\n{body}"
    );
    assert!(
        body.contains(labels::LL_REFCOUNT_IS_LAST_PHI),
        "the guarded decrement joins its answer with the null edge — body:\n{body}"
    );
}

#[test]
fn test_emit_try_unwrap_non_null_handle_has_no_null_guard() {
    let body = unwrap_body(PointerNullability::NonNull, false);
    assert!(
        !body.contains(labels::LL_REFCOUNT_DEC_NULL_CMP),
        "a non-null handle needs no null test — body:\n{body}"
    );
    assert!(
        !body.contains(labels::LL_REFCOUNT_IS_LAST_PHI),
        "with no null edge there is nothing to join — body:\n{body}"
    );
}

#[test]
fn test_emit_try_unwrap_non_class_payload_is_refused_with_a_typed_error() {
    let hir = with_probe(HirProgram::new(), HirType::Ptr(None), |operand| {
        node(
            OUTER_NODE,
            HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32)))),
            HirExprKind::TryUnwrapShared(Box::new(HirTryUnwrap {
                inner: Box::new(operand),
                nullability: PointerNullability::NonNull,
            })),
        )
    });
    let errors = compile_errors(&hir);
    assert!(
        refused_with(&errors, msg::SHARED_TRANSITION_NON_CLASS_LEAKED_PAST_SEMA),
        "got: {errors:?}"
    );
}

/// `downgrade` is one runtime call on the handle, which the weak shares the
/// refcount block with.
#[test]
fn test_emit_downgrade_calls_the_runtime_once_with_the_handle() {
    let hir = weak_program(shared, weak, HirExprKind::Downgrade);
    let body = probe_body(&hir);
    let call = defining_line(&body, labels::LL_DOWNGRADE);
    assert!(
        call.contains(&format!("@{}(ptr ", symbol::SHARED_DOWNGRADE)),
        "downgrade calls the runtime with the handle — line: {call}"
    );
    assert!(
        !body.contains("atomicrmw"),
        "the weak count is the runtime's to move — body:\n{body}"
    );
}

/// `upgrade` answers what the runtime answers, null included.
#[test]
fn test_emit_upgrade_returns_the_runtime_answer_unwrapped() {
    let hir = weak_program(weak, nullable_shared, HirExprKind::UpgradeWeak);
    let body = probe_body(&hir);
    let call = defining_line(&body, labels::LL_UPGRADE);
    assert!(
        call.contains(&format!("@{}(ptr ", symbol::WEAK_UPGRADE)),
        "upgrade calls the runtime with the weak handle — line: {call}"
    );
    assert!(
        !body.contains("icmp"),
        "null is the runtime's answer, not a branch here — body:\n{body}"
    );
}

/// A weak handle owns nothing: its drop is the one null-safe runtime call and
/// never frees the payload or runs its destructor, which a live strong owner
/// holds.
#[test]
fn test_emit_weak_dec_only_releases_the_weak_edge_and_never_the_payload() {
    let hir = weak_program(weak, weak, HirExprKind::WeakDec);
    let body = probe_body(&hir);
    let decrements = body
        .matches(&format!("@{}(", symbol::WEAK_DECREMENT))
        .count();
    assert_eq!(
        decrements, 1,
        "one runtime decrement of the weak edge — body:\n{body}"
    );
    for forbidden in [
        format!("@{}(", symbol::FREE),
        format!("@{}(", symbol::SHARED_FREE),
        format!("@{}(", symbol::SHARED_DEALLOC),
        DTOR.to_string(),
        "atomicrmw".to_string(),
        "icmp".to_string(),
    ] {
        assert!(
            !body.contains(&forbidden),
            "a weak drop must not emit `{forbidden}` — body:\n{body}"
        );
    }
}

#[test]
fn test_emit_downgrade_non_pointer_operand_is_refused_with_a_typed_error() {
    let hir = non_pointer_program(HirExprKind::Downgrade, HirType::Ptr(None));
    let errors = compile_errors(&hir);
    assert!(
        refused_with(&errors, "downgrade source: expected a pointer"),
        "got: {errors:?}"
    );
}

#[test]
fn test_emit_weak_dec_non_pointer_operand_is_refused_with_a_typed_error() {
    let hir = non_pointer_program(HirExprKind::WeakDec, HirType::Ptr(None));
    let errors = compile_errors(&hir);
    assert!(
        refused_with(&errors, "weak_dec source: expected a pointer"),
        "got: {errors:?}"
    );
}
