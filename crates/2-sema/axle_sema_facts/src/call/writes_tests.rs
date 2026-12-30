//! The guards of [`super::summarise`]: one refusal per store shape that can
//! move an array or reach the caller's storage, one per seed the engine must
//! not leave at its bottom, and the front-end bodies the summary exists for.

use std::collections::HashMap;

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::positions::{FieldIndex, TraitMethodIndex};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    AccessBytes, ArrayCountCheck, ArrayCountProof, ArrayElementCleanup, CopyBounds, FieldSlot,
    HirAllocStrategy, MachineForm, MemoryEffect, ParamPassing, PurityInfo, Reach,
};

use axle_hir::expr::{
    HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirNewArray,
    HirReallocSource,
};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::*;
use crate::test_support::analyze_code;

const CLASS: TypeId = TypeId::new(3);
const TRAIT: TypeId = TypeId::new(1);

fn sp() -> Span {
    Span::dummy()
}

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
}

fn int() -> HirExpr {
    expr(HirType::I32, HirExprKind::IntLiteral(1))
}

fn int_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

fn local(ty: HirType) -> HirExpr {
    expr(ty, HirExprKind::Local(LocalId::new(0)))
}

fn class_object() -> HirExpr {
    expr(
        HirType::HeapOwned(Box::new(HirType::User(CLASS))),
        HirExprKind::SelfExpr,
    )
}

fn statement(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), sp())
}

fn call_to(target: HirCallTarget) -> HirStmt {
    statement(expr(
        HirType::Unit,
        HirExprKind::Call(HirCallExpr {
            target,
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }),
    ))
}

fn call(callee: u32) -> HirStmt {
    call_to(HirCallTarget::Function(FunctionId::new(callee)))
}

fn trait_call(method_index: u32) -> HirStmt {
    call_to(HirCallTarget::TraitMethod {
        trait_id: TRAIT,
        method_index: TraitMethodIndex::new(method_index),
    })
}

fn store(target: HirLValue, value: HirExpr) -> HirStmt {
    statement(expr(
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(value),
        }),
    ))
}

fn field(receiver: HirExpr, index: u32) -> HirLValue {
    HirLValue::Field {
        receiver: Box::new(receiver),
        index: FieldIndex::new(index),
        origin: CLASS,
        bytes: AccessBytes::default(),
    }
}

fn element(receiver: HirExpr) -> HirLValue {
    HirLValue::Index {
        receiver: Box::new(receiver),
        idx: Box::new(int()),
        idx_signedness: Default::default(),
        check: Default::default(),
        len_source: Default::default(),
        bytes: AccessBytes::default(),
    }
}

fn scalar_field_store(index: u32) -> HirStmt {
    store(field(class_object(), index), int())
}

fn free_array() -> HirStmt {
    HirStmt::new(
        HirStmtKind::FreeArray {
            ptr: local(int_array()),
            element_cleanup: ArrayElementCleanup::None,
        },
        sp(),
    )
}

fn malloc(supersedes: Option<Box<HirReallocSource>>) -> HirStmt {
    statement(expr(
        int_array(),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(int()),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::default(),
            supersedes,
            confinement: Default::default(),
        }),
    ))
}

fn function(id: u32, stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        id: FunctionId::new(id),
        body: HirBlock::new(stmts, sp()),
        ..Default::default()
    }
}

fn program_of(functions: Vec<HirFunction>) -> HirProgram {
    let mut program = HirProgram::default();
    program.functions = functions;
    program
}

fn opaque(program: &HirProgram) -> Vec<CalleeWrites> {
    summarise(program, TraitPolicy::Opaque).expect("the call graph builds")
}

fn slot(index: u32) -> FieldSlot {
    FieldSlot {
        origin: CLASS,
        index: FieldIndex::new(index),
    }
}

fn stores(slots: &[u32]) -> CalleeWrites {
    CalleeWrites::ScalarStores {
        slots: slots.iter().copied().map(slot).collect(),
    }
}

fn pin(program: &mut HirProgram, id: u32) {
    program.purity.insert(
        FunctionId::new(id),
        PurityInfo {
            memory_effect: MemoryEffect::None,
            no_free: true,
            no_sync: true,
        },
    );
}

/// The summary of one function whose body is `stmts`.
fn alone(stmts: Vec<HirStmt>) -> CalleeWrites {
    opaque(&program_of(vec![function(0, stmts)])).remove(0)
}

#[test]
fn test_summarise_body_that_stores_nothing_is_nothing() {
    assert_eq!(alone(vec![]), CalleeWrites::Nothing);
    assert_eq!(
        alone(vec![store(
            HirLValue::Local(LocalId::new(0)),
            local(int_array())
        )]),
        CalleeWrites::Nothing,
        "rebinding its own local reaches nobody"
    );
}

#[test]
fn test_summarise_scalar_field_store_names_its_slot() {
    assert_eq!(alone(vec![scalar_field_store(2)]), stores(&[2]));
}

#[test]
fn test_summarise_scalar_element_store_names_no_slot() {
    assert_eq!(
        alone(vec![store(element(local(int_array())), int())]),
        CalleeWrites::scalar_element()
    );
}

/// The refusals: each can move an array or write bytes no place bounds.
#[test]
fn test_summarise_unbounded_stores_are_anything() {
    let raw_object = expr(
        HirType::Ptr(Some(Box::new(HirType::User(CLASS)))),
        HirExprKind::NullLiteral,
    );
    let source = HirReallocSource {
        old: Box::new(local(int_array())),
        preserved: Box::new(int()),
        copy_bounds: CopyBounds::Proven,
    };
    let refusals = [
        (
            "array into a field",
            store(field(class_object(), 0), local(int_array())),
        ),
        (
            "struct into a field",
            store(
                field(class_object(), 0),
                local(HirType::User(TypeId::new(9))),
            ),
        ),
        (
            "scalar through a raw pointer field",
            store(field(raw_object, 0), int()),
        ),
        (
            "element through a raw pointer",
            store(element(local(HirType::Ptr(None))), int()),
        ),
        (
            "deref store",
            store(HirLValue::Deref(Box::new(local(HirType::Ptr(None)))), int()),
        ),
        ("realloc supersession", malloc(Some(Box::new(source)))),
        ("a release", free_array()),
    ];
    for (what, stmt) in refusals {
        assert_eq!(alone(vec![stmt]), CalleeWrites::Anything, "{what}");
    }
    assert_eq!(
        alone(vec![malloc(None)]),
        CalleeWrites::Nothing,
        "a fresh allocation is the frame's own"
    );
}

/// A whole-value store into a parameter passed by address writes the caller's
/// struct; the same store into one passed by value is the callee's copy.
#[test]
fn test_summarise_rebinding_a_by_address_parameter_is_anything() {
    let rebind = || store(HirLValue::Param(ParamId::new(0)), int());
    let with_param = |passing| {
        let mut f = function(0, vec![rebind()]);
        f.params.push(HirParameter {
            id: ParamId::new(0),
            passing,
            ..Default::default()
        });
        opaque(&program_of(vec![f])).remove(0)
    };
    assert_eq!(with_param(ParamPassing::ByValue), CalleeWrites::Nothing);
    assert_eq!(with_param(ParamPassing::ByAddress), CalleeWrites::Anything);
}

#[test]
fn test_summarise_slots_accumulate_up_the_call_chain() {
    let summaries = opaque(&program_of(vec![
        function(0, vec![scalar_field_store(2)]),
        function(1, vec![call(0), scalar_field_store(5)]),
        function(2, vec![call(1)]),
    ]));
    assert_eq!(summaries[1], stores(&[2, 5]));
    assert_eq!(summaries[2], stores(&[2, 5]));
}

#[test]
fn test_summarise_freeing_or_arena_callee_makes_its_caller_anything() {
    let mut arena = function(1, vec![]);
    arena.uses_arena = true;
    let summaries = opaque(&program_of(vec![
        function(0, vec![free_array()]),
        arena,
        function(2, vec![call(0)]),
        function(3, vec![call(1)]),
    ]));
    assert_eq!(summaries[2], CalleeWrites::Anything, "a freeing callee");
    assert_eq!(summaries[3], CalleeWrites::Anything, "an arena callee");
}

/// Every shape that is not a source body is seeded at the top: the engine's
/// bottom is `Nothing`, so a node left unseeded would read as writing nothing.
#[test]
fn test_summarise_bodies_that_are_not_source_are_anything_and_taint_their_callers() {
    let not_source: [fn(&mut HirFunction); 4] = [
        |f| f.set_machine(MachineForm::Unlowered),
        |f| f.is_template_body = true,
        |f| f.reach = Reach::Unreached,
        |f| f.is_native = true,
    ];
    for shape in not_source {
        let mut f = function(0, vec![]);
        shape(&mut f);
        let summaries = opaque(&program_of(vec![f, function(1, vec![call(0)])]));
        assert_eq!(summaries[0], CalleeWrites::Anything);
        assert_eq!(summaries[1], CalleeWrites::Anything);
    }
}

#[test]
fn test_summarise_purity_pinned_native_is_nothing_and_so_is_its_caller() {
    let mut native = function(0, vec![]);
    native.is_native = true;
    let mut program = program_of(vec![native, function(1, vec![call(0)])]);
    pin(&mut program, 0);
    assert_eq!(opaque(&program), vec![CalleeWrites::Nothing; 2]);
}

/// The pin is a proof: what the graph says of the pinned body's callees does
/// not lower it below that proof.
#[test]
fn test_summarise_pinned_function_receives_nothing_from_its_callees() {
    let mut native = function(0, vec![]);
    native.is_native = true;
    let mut program = program_of(vec![native, function(1, vec![call(0)])]);
    pin(&mut program, 1);
    let summaries = opaque(&program);
    assert_eq!(summaries[0], CalleeWrites::Anything);
    assert_eq!(summaries[1], CalleeWrites::Nothing);
}

/// A read-only stamp is not evidence the body cannot free.
#[test]
fn test_summarise_read_only_purity_without_no_free_is_not_a_pin() {
    let mut native = function(0, vec![]);
    native.is_native = true;
    let mut program = program_of(vec![native]);
    program.purity.insert(
        FunctionId::new(0),
        PurityInfo {
            memory_effect: MemoryEffect::ReadOnly,
            no_free: false,
            no_sync: false,
        },
    );
    assert_eq!(opaque(&program)[0], CalleeWrites::Anything);
}

/// The summary is about stores, not about returning: every member of a
/// recursive cycle carries the stores of the whole cycle, and whether it
/// returns is the reader's question.
#[test]
fn test_summarise_recursion_joins_its_members_stores_across_the_cycle() {
    let summaries = opaque(&program_of(vec![
        function(0, vec![call(1)]),
        function(1, vec![call(0), scalar_field_store(4)]),
    ]));
    assert_eq!(summaries, vec![stores(&[4]); 2]);
}

#[test]
fn test_summarise_unresolved_and_intrinsic_targets() {
    let indirect = HirCallTarget::Indirect(Box::new(expr(HirType::Unit, HirExprKind::NullLiteral)));
    assert_eq!(alone(vec![call_to(indirect)]), CalleeWrites::Anything);
    assert_eq!(
        alone(vec![call_to(HirCallTarget::Constructor(CLASS))]),
        CalleeWrites::Anything
    );
    assert_eq!(
        alone(vec![call(7)]),
        CalleeWrites::Anything,
        "a callee no table holds"
    );
}

/// `functions` with one dispatch row of `TRAIT` per entry of `rows`.
fn expanded(functions: Vec<HirFunction>, rows: &[&[u32]]) -> Vec<CalleeWrites> {
    let program = program_of(functions);
    let table: HashMap<TypeId, Vec<Vec<FunctionId>>> = HashMap::from([(
        TRAIT,
        rows.iter()
            .map(|row| row.iter().copied().map(FunctionId::new).collect())
            .collect(),
    )]);
    let rows = TraitRows::from_table(table);
    summarise(&program, TraitPolicy::Expand(&rows)).expect("the call graph builds")
}

#[test]
fn test_summarise_trait_call_is_anything_when_opaque_and_the_join_of_its_rows_when_expanded() {
    let functions = || {
        vec![
            function(0, vec![trait_call(0)]),
            function(1, vec![scalar_field_store(2)]),
            function(2, vec![scalar_field_store(5)]),
        ]
    };
    assert_eq!(opaque(&program_of(functions()))[0], CalleeWrites::Anything);
    assert_eq!(expanded(functions(), &[&[1], &[2]])[0], stores(&[2, 5]));
}

#[test]
fn test_summarise_trait_call_is_anything_when_a_row_lacks_the_slot() {
    let summaries = expanded(
        vec![
            function(0, vec![trait_call(1)]),
            function(1, vec![]),
            function(2, vec![]),
        ],
        &[&[1, 2], &[2]],
    );
    assert_eq!(summaries[0], CalleeWrites::Anything);
}

#[test]
fn test_summarise_trait_call_is_anything_when_one_row_frees() {
    let summaries = expanded(
        vec![
            function(0, vec![trait_call(0)]),
            function(1, vec![]),
            function(2, vec![free_array()]),
        ],
        &[&[1], &[2]],
    );
    assert_eq!(summaries[0], CalleeWrites::Anything);
}

/// Through the front end: a loop and a branch are no reason to refuse, which
/// is what the purity classifier, which admits neither, cannot say.
#[test]
fn test_summarise_front_end_loop_writing_only_locals_is_nothing_and_its_storing_twin_is_not() {
    let source = "fn sumTo(a : i64[], n : i64) : i64 {\n\
                      var s : i64 = 0;\n\
                      var i : i64 = 0;\n\
                      while (i < n) {\n\
                          if (i < a.length) { s = s + a[i]; }\n\
                          i = i + 1;\n\
                      }\n\
                      return s;\n\
                  }\n\
                  fn clearTo(mut a : i64[], n : i64) : i64 {\n\
                      var i : i64 = 0;\n\
                      while (i < n) {\n\
                          if (i < a.length) { a[i] = 0; }\n\
                          i = i + 1;\n\
                      }\n\
                      return n;\n\
                  }\n";
    let program = analyze_code(source).expect("the fixture compiles");
    let summaries = opaque(&program);
    let of = |name: &str| {
        let node = program
            .functions
            .iter()
            .position(|f| f.name == name)
            .unwrap_or_else(|| panic!("no function named {name}"));
        summaries[node].clone()
    };
    assert_eq!(of("sumTo"), CalleeWrites::Nothing);
    assert_eq!(of("clearTo"), CalleeWrites::scalar_element());
}

/// A builtin answers from its declared effect: `println` writes only stdout.
/// Reddens when a bodiless target is read as writing anything regardless.
#[test]
fn test_at_call_without_a_body_stdout_builtin_writes_nothing() {
    let println = axle_hir_core::tables::builtins::id_for(axle_common::abi::fn_name::PRINTLN)
        .expect("println is a builtin");
    assert_eq!(
        at_call_without_a_body(&HirCallTarget::Builtin(println)),
        CalleeWrites::Nothing
    );
}

/// A constructor, a trait slot, a function value, an import and a builtin id
/// past the table name no body that bounds what they write. Reddens when any
/// of them is read as writing nothing.
#[test]
fn test_at_call_without_a_body_unread_targets_write_anything() {
    let targets = [
        HirCallTarget::Constructor(CLASS),
        HirCallTarget::TraitMethod {
            trait_id: TRAIT,
            method_index: TraitMethodIndex::new(0),
        },
        HirCallTarget::Indirect(Box::new(int())),
        HirCallTarget::Import(axle_hir_core::ids::ImportId::new(0)),
        HirCallTarget::Builtin(axle_hir_core::ids::BuiltinId::new(u32::MAX)),
    ];
    for target in targets {
        assert_eq!(
            at_call_without_a_body(&target),
            CalleeWrites::Anything,
            "{target:?}"
        );
    }
}
