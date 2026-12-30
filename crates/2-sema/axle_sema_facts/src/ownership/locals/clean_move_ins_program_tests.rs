//! The per-program table of clean move-in temps, and the rule that counts a move
//! per execution.

use std::collections::HashSet;

use axle_common::{DataInit, Mutability};
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, HirAllocStrategy};

use axle_hir::expr::{
    CallEffect, HirAssignExpr, HirCallExpr, HirCallTarget, HirConditional, HirExpr, HirExprKind,
    HirLValue, HirNewArray,
};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl, HirWhileStmt};

use super::{clean_move_in_locals, CleanMoveIns};
use crate::ownership::provenance::{NoPremises, Premises};
use crate::ownership::retention::OwnershipFacts;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I8, kind)
}

fn new_array(count: HirExpr) -> HirExpr {
    expr(HirExprKind::NewArray(HirNewArray {
        elem: HirType::I8,
        count: Box::new(count),
        strategy: HirAllocStrategy::LibcUnzeroed,
        count_proof: Box::new(ArrayCountProof {
            check: ArrayCountCheck::None,
            ..Default::default()
        }),
        data_init: DataInit::default(),
        supersedes: None,
        confinement: Default::default(),
    }))
}

const FRESH: LocalId = LocalId::new(0);
const ALIAS: LocalId = LocalId::new(1);

fn declare(local: LocalId, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: format!("l{local}"),
            ty: HirType::I8,
            init: Some(init),
            mutability: Mutability::Immutable,
        }),
        Span::dummy(),
    )
}

fn body_of(stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        body: HirBlock::new(stmts, Span::dummy()),
        ..Default::default()
    }
}

/// `let l0 = new i8[4];` — a fresh allocation nothing else names.
fn lone_fresh_temp() -> HirFunction {
    body_of(vec![declare(
        FRESH,
        new_array(expr(HirExprKind::IntLiteral(4))),
    )])
}

/// `let l0 = new i8[4]; let l1 = l0;` — the second binding aliases the
/// first, which is therefore no sole owner.
fn aliased_temp() -> HirFunction {
    body_of(vec![
        declare(FRESH, new_array(expr(HirExprKind::IntLiteral(4)))),
        declare(ALIAS, expr(HirExprKind::Local(FRESH))),
    ])
}

fn two_body_program() -> HirProgram {
    let mut program = HirProgram::new();
    program.push_function(lone_fresh_temp());
    program.push_function(aliased_temp());
    program
}

#[test]
fn test_clean_move_ins_answers_each_body_as_the_per_body_walk_does() {
    let program = two_body_program();
    let ownership = OwnershipFacts::build(&program);
    let table = CleanMoveIns::of(&program, &ownership, &NoPremises);
    for f in &program.functions {
        assert_eq!(
            table.in_body(f),
            &clean_move_in_locals(f, &ownership, &NoPremises),
            "function {}",
            u32::from(f.id)
        );
    }
}

#[test]
fn test_clean_move_ins_keeps_two_bodies_apart() {
    // Both bodies declare local 0: only the id of the function tells the
    // clean one from the aliased one.
    let program = two_body_program();
    let ownership = OwnershipFacts::build(&program);
    let table = CleanMoveIns::of(&program, &ownership, &NoPremises);
    assert!(table.in_body(&program.functions[0]).contains(&FRESH));
    assert!(!table.in_body(&program.functions[1]).contains(&FRESH));
}

#[test]
fn test_clean_move_ins_of_a_function_outside_the_program_is_empty() {
    let program = two_body_program();
    let ownership = OwnershipFacts::build(&program);
    let table = CleanMoveIns::of(&program, &ownership, &NoPremises);
    let stranger = HirFunction {
        id: FunctionId::new(99),
        ..lone_fresh_temp()
    };
    assert!(table.in_body(&stranger).is_empty());
}

#[test]
fn test_clean_move_ins_of_an_empty_program_knows_no_body() {
    let program = HirProgram::new();
    let ownership = OwnershipFacts::build(&program);
    let table = CleanMoveIns::of(&program, &ownership, &NoPremises);
    assert!(table.in_body(&lone_fresh_temp()).is_empty());
}

// -- A heap array literal takes its elements over ------------------

const SECOND_LITERAL: LocalId = LocalId::new(2);

fn heap_literal_over(element: LocalId) -> HirExpr {
    expr(HirExprKind::HeapArrayInit {
        elements: vec![expr(HirExprKind::Local(element))],
        strategy: HirAllocStrategy::LibcUnzeroed,
    })
}

#[test]
fn test_clean_move_ins_keeps_a_local_one_heap_literal_takes() {
    let f = body_of(vec![
        declare(FRESH, new_array(expr(HirExprKind::IntLiteral(4)))),
        declare(ALIAS, heap_literal_over(FRESH)),
    ]);
    let ownership = OwnershipFacts::build(&HirProgram::new());
    assert!(clean_move_in_locals(&f, &ownership, &NoPremises).contains(&FRESH));
}

#[test]
fn test_clean_move_ins_refuses_a_local_two_heap_literals_take() {
    let f = body_of(vec![
        declare(FRESH, new_array(expr(HirExprKind::IntLiteral(4)))),
        declare(ALIAS, heap_literal_over(FRESH)),
        declare(SECOND_LITERAL, heap_literal_over(FRESH)),
    ]);
    let ownership = OwnershipFacts::build(&HirProgram::new());
    assert!(!clean_move_in_locals(&f, &ownership, &NoPremises).contains(&FRESH));
}

// -- A move is counted per execution, not per mention --------------

const INNER: LocalId = LocalId::new(3);

fn fresh_buffer() -> HirExpr {
    new_array(expr(HirExprKind::IntLiteral(4)))
}

/// `*0 = local;` — the value of `local` parked in a slot.
fn park(local: LocalId) -> HirStmt {
    park_value(expr(HirExprKind::Local(local)))
}

/// `*0 = value;`
fn park_value(value: HirExpr) -> HirStmt {
    let store = HirExprKind::Assign(HirAssignExpr {
        target: HirLValue::Deref(Box::new(expr(HirExprKind::IntLiteral(0)))),
        value: Box::new(value),
    });
    HirStmt::new(HirStmtKind::Expression(expr(store)), Span::dummy())
}

/// `local;` — a read that aliases nothing and moves nothing.
fn read(local: LocalId) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(expr(HirExprKind::Local(local))),
        Span::dummy(),
    )
}

fn while_running(body: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: expr(HirExprKind::BoolLiteral(true)),
            body: HirBlock::new(body, Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    )
}

fn clean_temps_of(stmts: Vec<HirStmt>) -> HashSet<LocalId> {
    let ownership = OwnershipFacts::build(&HirProgram::new());
    clean_move_in_locals(&body_of(stmts), &ownership, &NoPremises)
}

#[test]
fn test_clean_move_ins_keeps_a_temp_moved_once_in_straight_line() {
    let clean = clean_temps_of(vec![declare(FRESH, fresh_buffer()), park(FRESH)]);
    assert!(clean.contains(&FRESH));
}

#[test]
fn test_clean_move_ins_refuses_a_move_under_a_loop_the_definition_is_outside_of() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        while_running(vec![park(FRESH)]),
    ]);
    assert!(!clean.contains(&FRESH));
}

#[test]
fn test_clean_move_ins_keeps_a_temp_defined_and_moved_inside_the_same_loop() {
    let clean = clean_temps_of(vec![while_running(vec![
        declare(INNER, fresh_buffer()),
        park(INNER),
    ])]);
    assert!(clean.contains(&INNER));
}

#[test]
fn test_clean_move_ins_refuses_a_heap_literal_under_a_loop_the_definition_is_outside_of() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        while_running(vec![declare(ALIAS, heap_literal_over(FRESH))]),
    ]);
    assert!(!clean.contains(&FRESH));
}

#[test]
fn test_clean_move_ins_refuses_a_read_after_the_move() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        park(FRESH),
        read(FRESH),
    ]);
    assert!(!clean.contains(&FRESH));
}

#[test]
fn test_clean_move_ins_keeps_a_read_before_the_move() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        read(FRESH),
        park(FRESH),
    ]);
    assert!(clean.contains(&FRESH));
}

#[test]
fn test_clean_move_ins_refuses_a_read_after_a_heap_literal_took_it() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        declare(ALIAS, heap_literal_over(FRESH)),
        read(FRESH),
    ]);
    assert!(!clean.contains(&FRESH));
}

// -- A choice gives away every name it may yield --------------------

/// `true ? taken : otherwise`
fn choice(taken: HirExpr, otherwise: HirExpr) -> HirExpr {
    expr(HirExprKind::Ternary(HirConditional {
        cond: Box::new(expr(HirExprKind::BoolLiteral(true))),
        then_expr: Box::new(taken),
        else_expr: Box::new(otherwise),
    }))
}

fn named(local: LocalId) -> HirExpr {
    expr(HirExprKind::Local(local))
}

#[test]
fn test_clean_move_ins_keeps_the_names_one_choice_moves_once() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        declare(INNER, fresh_buffer()),
        park_value(choice(named(FRESH), choice(named(INNER), fresh_buffer()))),
    ]);
    assert!(clean.contains(&FRESH));
    assert!(clean.contains(&INNER));
}

/// Whichever of its two paths runs, the store takes the name once.
#[test]
fn test_clean_move_ins_keeps_a_name_two_paths_of_one_choice_yield() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        park_value(choice(named(FRESH), choice(fresh_buffer(), named(FRESH)))),
    ]);
    assert!(clean.contains(&FRESH));
}

#[test]
fn test_clean_move_ins_refuses_a_name_a_choice_moves_on_each_turn() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        while_running(vec![park_value(choice(fresh_buffer(), named(FRESH)))]),
    ]);
    assert!(!clean.contains(&FRESH));
}

#[test]
fn test_clean_move_ins_refuses_a_name_two_choices_move() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        park_value(choice(named(FRESH), fresh_buffer())),
        park_value(choice(fresh_buffer(), choice(named(FRESH), fresh_buffer()))),
    ]);
    assert!(!clean.contains(&FRESH));
}

#[test]
fn test_clean_move_ins_refuses_a_name_read_after_a_choice_moved_it() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        park_value(choice(named(FRESH), fresh_buffer())),
        read(FRESH),
    ]);
    assert!(!clean.contains(&FRESH));
}

/// The second name may hold the same buffer, and it is no slot.
#[test]
fn test_clean_move_ins_refuses_a_name_a_choice_gives_a_second_name() {
    let clean = clean_temps_of(vec![
        declare(FRESH, fresh_buffer()),
        declare(ALIAS, choice(named(FRESH), fresh_buffer())),
        park(FRESH),
    ]);
    assert!(!clean.contains(&FRESH));
}

// -- A call that hands its result over gives a new value ------------

/// A reader that proved the one callee of these bodies hands its result over.
struct EveryCallHandsOver;

impl Premises for EveryCallHandsOver {
    fn call_hands_over(&self, _target: &HirCallTarget) -> bool {
        true
    }
}

fn made_by_a_call() -> HirExpr {
    expr(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(0)),
        args: Vec::new(),
        callee_span: Span::dummy(),
        effect: CallEffect::default(),
    }))
}

fn is_clean(stmts: Vec<HirStmt>, known: &impl Premises) -> bool {
    let ownership = OwnershipFacts::build(&HirProgram::new());
    clean_move_in_locals(&body_of(stmts), &ownership, known).contains(&FRESH)
}

/// `let t = make(); slot = t;`: the reader's verdict on `make` decides.
#[test]
fn test_clean_move_ins_keeps_a_call_result_the_reader_knows_is_handed_over() {
    let stored = || vec![declare(FRESH, made_by_a_call()), park(FRESH)];
    assert!(is_clean(stored(), &EveryCallHandsOver));
    assert!(!is_clean(stored(), &NoPremises));
}

#[test]
fn test_clean_move_ins_refuses_a_handed_over_result_two_slots_take() {
    let twice = vec![declare(FRESH, made_by_a_call()), park(FRESH), park(FRESH)];
    assert!(!is_clean(twice, &EveryCallHandsOver));
    let each_turn = vec![
        declare(FRESH, made_by_a_call()),
        while_running(vec![park(FRESH)]),
    ];
    assert!(!is_clean(each_turn, &EveryCallHandsOver));
}

#[test]
fn test_clean_move_ins_refuses_a_handed_over_result_read_after_its_move() {
    let read_later = vec![declare(FRESH, made_by_a_call()), park(FRESH), read(FRESH)];
    assert!(!is_clean(read_later, &EveryCallHandsOver));
    let second_name = vec![
        declare(FRESH, made_by_a_call()),
        declare(ALIAS, expr(HirExprKind::Local(FRESH))),
        park(FRESH),
    ];
    assert!(!is_clean(second_name, &EveryCallHandsOver));
}
