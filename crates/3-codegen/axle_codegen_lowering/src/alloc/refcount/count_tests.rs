//! Unit tests of the `count` module.

use axle_common::limits;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{LastDrop, PointerNullability, RefcountAtomicity};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use super::REFCOUNT_LAST_DROP;
use crate::compile_hir_to_module;
use crate::labels;
use crate::optimization::branch_weights::BranchProfile;
use crate::test_support::{defining_line, function_body, position_of};

/// Name of the function every fixture touches the count from.
const TOUCH: &str = "touch";
/// The two spellings of the count operation, in the order the tests visit them.
const BOTH_ATOMICITIES: [RefcountAtomicity; 2] =
    [RefcountAtomicity::Atomic, RefcountAtomicity::Plain];

fn sp() -> Span {
    Span::dummy()
}

/// The first line holding every one of `parts`.
fn line_with<'a>(body: &'a str, parts: &[&str]) -> &'a str {
    body.lines()
        .find(|line| parts.iter().all(|part| line.contains(part)))
        .unwrap_or_else(|| panic!("no line holds {parts:?} — body:\n{body}"))
}

/// `class Cell { n : i32 }`, the class a shared handle points at.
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

/// The body of `fn touch(c : shared<Cell>) { <site> }`, `site` building the
/// count operation over the parameter.
fn touch_body(site: impl FnOnce(TypeId, HirExpr) -> HirExprKind) -> String {
    function_body(&touch_module(site), TOUCH)
}

/// The whole module [`touch_body`] cuts its function from, metadata included.
fn touch_module(site: impl FnOnce(TypeId, HirExpr) -> HirExprKind) -> String {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    let shared_ty = HirType::HeapShared(Box::new(HirType::User(cell)));
    let operand = HirExpr::new(
        HirNodeId::new(2),
        sp(),
        shared_ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let touch = HirExpr::new(
        HirNodeId::new(1),
        sp(),
        shared_ty.clone(),
        site(cell, operand),
    );
    hir.push_function(HirFunction {
        name: TOUCH.into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "c".into(),
            ty: shared_ty,
            ..Default::default()
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(touch), sp())],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

fn increment_body(atomicity: RefcountAtomicity) -> String {
    touch_body(|cell, operand| HirExprKind::RefcountInc {
        nullability: PointerNullability::NonNull,
        class_id: Some(cell),
        inner: Box::new(operand),
        atomicity,
    })
}

fn decrement_body(atomicity: RefcountAtomicity) -> String {
    touch_body(|cell, operand| HirExprKind::RefcountDec {
        nullability: PointerNullability::NonNull,
        class_id: Some(cell),
        inner: Box::new(operand),
        atomicity,
        last_drop: LastDrop::Possible,
    })
}

/// An atomic bump is one `atomicrmw add monotonic` on the strong slot: the
/// caller already holds a reference, so the bump orders nothing.
#[test]
fn test_strong_count_atomic_increment_is_one_monotonic_add_on_the_strong_slot() {
    let body = increment_body(RefcountAtomicity::Atomic);
    let bump = defining_line(&body, labels::LL_REFCOUNT_INC);
    assert!(
        bump.contains(&format!(
            "atomicrmw add ptr %{}, i32 1 monotonic",
            labels::LL_REFCOUNT_STRONG_GEP
        )),
        "an atomic bump is a monotonic add on the strong slot — line: {bump}"
    );
}

/// A plain bump is load, add, store over the same slot, in that order, and
/// nothing atomic.
#[test]
fn test_strong_count_plain_increment_is_load_add_store_without_atomics() {
    let body = increment_body(RefcountAtomicity::Plain);
    assert!(
        !body.contains("atomicrmw"),
        "a thread-confined bump needs no atomic — body:\n{body}"
    );
    let load = line_with(&body, &["= load i32", labels::LL_REFCOUNT_STRONG_GEP]);
    let add = line_with(&body, &["= add ", "i32 %rc.inc, 1"]);
    let store = line_with(&body, &["store i32", labels::LL_REFCOUNT_STRONG_GEP]);
    let (load_at, add_at, store_at) = (
        position_of(&body, load),
        position_of(&body, add),
        position_of(&body, store),
    );
    assert!(
        load_at < add_at && add_at < store_at,
        "the slot is read, bumped, then written back — body:\n{body}"
    );
}

/// The overflow test reads the value the bump observed, not the one it wrote:
/// the abort fires when the count was already at its ceiling.
#[test]
fn test_strong_count_increment_overflow_test_reads_the_observed_value() {
    for atomicity in BOTH_ATOMICITIES {
        let body = increment_body(atomicity);
        let compare = defining_line(&body, labels::LL_REFCOUNT_INC_OVF_CMP);
        assert!(
            compare.contains(&format!("icmp eq i32 %{}, -1", labels::LL_REFCOUNT_INC)),
            "{atomicity:?}: the ceiling test reads the pre-bump count — line: {compare}"
        );
    }
}

/// An atomic drop is one `atomicrmw sub release`: the release publishes the
/// holder's earlier writes to whoever frees.
#[test]
fn test_strong_count_atomic_decrement_is_one_release_sub_on_the_strong_slot() {
    let body = decrement_body(RefcountAtomicity::Atomic);
    let drop = defining_line(&body, labels::LL_REFCOUNT_DEC);
    assert!(
        drop.contains(&format!(
            "atomicrmw sub ptr %{}, i32 1 release",
            labels::LL_REFCOUNT_STRONG_GEP
        )),
        "an atomic drop is a release sub on the strong slot — line: {drop}"
    );
}

/// A plain drop is load, sub, store over the same slot, in that order, with
/// neither an atomic nor a fence.
#[test]
fn test_strong_count_plain_decrement_is_load_sub_store_without_atomics_or_fence() {
    let body = decrement_body(RefcountAtomicity::Plain);
    assert!(
        !body.contains("atomicrmw") && !body.contains("fence"),
        "a thread-confined drop synchronises with nobody — body:\n{body}"
    );
    let load = line_with(&body, &["= load i32", labels::LL_REFCOUNT_STRONG_GEP]);
    let sub = line_with(&body, &["= sub ", "i32 %rc.dec, 1"]);
    let store = line_with(&body, &["store i32", labels::LL_REFCOUNT_STRONG_GEP]);
    let (load_at, sub_at, store_at) = (
        position_of(&body, load),
        position_of(&body, sub),
        position_of(&body, store),
    );
    assert!(
        load_at < sub_at && sub_at < store_at,
        "the slot is read, dropped, then written back — body:\n{body}"
    );
}

/// Whoever observed the count at the last-drop sentinel owns the release, so
/// the test reads the pre-drop value under both spellings.
#[test]
fn test_strong_count_decrement_last_drop_test_reads_the_observed_value() {
    for atomicity in BOTH_ATOMICITIES {
        let body = decrement_body(atomicity);
        let at_most_last = defining_line(&body, labels::LL_REFCOUNT_AT_MOST_LAST);
        assert!(
            at_most_last.contains(&format!(
                "icmp ule i32 %{}, {REFCOUNT_LAST_DROP}",
                labels::LL_REFCOUNT_DEC
            )),
            "{atomicity:?}: the sentinel compares the pre-drop count — line: {at_most_last}"
        );
    }
}

/// A drop past zero is detected on the count the drop observed.
#[test]
fn test_strong_count_decrement_underflow_test_reads_the_observed_value() {
    for atomicity in BOTH_ATOMICITIES {
        let body = decrement_body(atomicity);
        let underflow = defining_line(&body, labels::LL_REFCOUNT_DEC_UF_CMP);
        assert!(
            underflow.contains(&format!("icmp eq i32 %{}, 0", labels::LL_REFCOUNT_DEC)),
            "{atomicity:?}: the underflow test reads the pre-drop count — line: {underflow}"
        );
    }
}

/// The strong count sits one header below the user pointer, whichever
/// operation reaches it.
#[test]
fn test_strong_count_slot_is_the_header_offset_below_the_user_pointer() {
    let offset = format!("i64 {}", limits::SHARED_STRONG_OFFSET);
    for body in [
        increment_body(RefcountAtomicity::Atomic),
        decrement_body(RefcountAtomicity::Atomic),
    ] {
        let slot = defining_line(&body, labels::LL_REFCOUNT_STRONG_GEP);
        assert!(
            slot.contains(&offset),
            "the slot is addressed by the header offset — line: {slot}"
        );
    }
}

/// A bump orders nothing and a drop releases: neither borrows the other's
/// ordering, and only the drop is followed by an acquire on the last edge.
#[test]
fn test_strong_count_orderings_are_monotonic_for_bump_and_release_for_drop() {
    let bump = increment_body(RefcountAtomicity::Atomic);
    assert!(
        !bump.contains("release") && !bump.contains("fence"),
        "a bump carries no release and no fence — body:\n{bump}"
    );
    let drop = decrement_body(RefcountAtomicity::Atomic);
    assert!(
        drop.contains("release") && drop.contains("fence acquire"),
        "a drop releases and the last edge acquires — body:\n{drop}"
    );
    assert!(
        !drop.contains("monotonic"),
        "a drop must not weaken itself to monotonic — body:\n{drop}"
    );
}

/// The weights on the branch that tests a nullable handle, `(null, not null)`.
fn null_test_weights(ir: &str, null_test: &str) -> String {
    let body = function_body(ir, TOUCH);
    let branch = line_with(&body, &["br i1", null_test]);
    let (_, node) = branch
        .split_once("!prof ")
        .unwrap_or_else(|| panic!("the null test carries no weight: {branch}"));
    line_with(ir, &[&format!("{node} = ")]).to_owned()
}

/// A nullable handle is rarely null: both updates weigh the skipping edge cold.
#[test]
fn test_strong_count_of_a_nullable_handle_weighs_the_null_edge_cold() {
    let increment = touch_module(|cell, operand| HirExprKind::RefcountInc {
        nullability: PointerNullability::MaybeNull,
        class_id: Some(cell),
        inner: Box::new(operand),
        atomicity: RefcountAtomicity::Atomic,
    });
    let decrement = touch_module(|cell, operand| HirExprKind::RefcountDec {
        nullability: PointerNullability::MaybeNull,
        class_id: Some(cell),
        inner: Box::new(operand),
        atomicity: RefcountAtomicity::Atomic,
        last_drop: LastDrop::Possible,
    });

    let (hot, cold) = BranchProfile::NullCheck.weights();
    let expected = format!("i32 {cold}, i32 {hot}");
    let cases = [
        (increment, labels::LL_REFCOUNT_INC_NULL_CMP),
        (decrement, labels::LL_REFCOUNT_DEC_NULL_CMP),
    ];
    for (ir, null_test) in cases {
        let weights = null_test_weights(&ir, null_test);
        assert!(weights.contains(&expected), "{null_test}: {weights}");
    }
}

/// A handle proven non-null is updated with no test of it.
#[test]
fn test_strong_count_of_a_non_null_handle_tests_no_null() {
    for atomicity in BOTH_ATOMICITIES {
        assert!(!increment_body(atomicity).contains(labels::LL_REFCOUNT_INC_NULL_CMP));
        assert!(!decrement_body(atomicity).contains(labels::LL_REFCOUNT_DEC_NULL_CMP));
    }
}
