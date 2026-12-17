//! The decision-journal lines `loop_arena_scope` files: one per loop that bumps
//! arena storage, the route each refusal names, and the guarantee that
//! recording moves no stamp.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::{HirArenaAllocation, HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl, HirWhileStmt};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::{compute, PASS_NAME};

const ALLOC_NODE: u32 = 31;
const ESCAPE_NODE: u32 = 32;
const OUTER_ALLOC_NODE: u32 = 33;
const OUTER_LOCAL: u32 = 0;
const BODY_LOCAL: u32 = 1;

fn span() -> Span {
    Span::new(0, 1)
}

fn expr_at(node: u32, kind: HirExprKind, ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(node), span(), ty, kind)
}

fn arena_type() -> HirType {
    HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0))
}

fn arena_alloc() -> HirExpr {
    arena_alloc_at(ALLOC_NODE)
}

fn arena_alloc_at(node: u32) -> HirExpr {
    let allocation = HirArenaAllocation {
        ty: TypeId::new(0),
        args: vec![],
        arena: ArenaId::new(0),
        strategy: HirAllocStrategy::ArenaBump,
        unwind: Default::default(),
        finalizer: None,
        ctor_fid: None,
        ctor: Default::default(),
    };
    expr_at(node, HirExprKind::ArenaAlloc(allocation), arena_type())
}

fn declare(local: u32, init: Option<HirExpr>) -> HirStmt {
    let decl = HirVariableDecl {
        local: LocalId::new(local),
        name: "p".into(),
        ty: arena_type(),
        init,
        mutability: Mutability::Mutable,
    };
    HirStmt::new(HirStmtKind::VariableDecl(decl), span())
}

/// `target = arena T()`, the assignment at node `ESCAPE_NODE`.
fn store_alloc_into(target: HirLValue) -> HirStmt {
    let store = HirAssignExpr {
        target,
        value: Box::new(arena_alloc()),
    };
    let expr = expr_at(ESCAPE_NODE, HirExprKind::Assign(store), HirType::Unit);
    HirStmt::new(HirStmtKind::Expression(expr), span())
}

fn while_over(body: Vec<HirStmt>) -> HirStmt {
    let condition = expr_at(0, HirExprKind::BoolLiteral(true), HirType::Bool);
    let stmt = HirWhileStmt {
        condition,
        body: HirBlock::new(body, span()),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    HirStmt::new(HirStmtKind::While(stmt), span())
}

fn program_of(stmts: Vec<HirStmt>) -> HirProgram {
    let function = HirFunction {
        name: "f".into(),
        body: HirBlock::new(stmts, span()),
        span: span(),
        ..Default::default()
    };
    let mut program = HirProgram::new();
    program.push_function(function);
    program
}

fn journalled(program: &mut HirProgram) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    compute(program);
    recording.take()
}

fn only(log: Vec<Decision>) -> Decision {
    assert_eq!(log.len(), 1, "one loop files one line: {log:?}");
    let line = log
        .into_iter()
        .next()
        .expect("the length was just asserted");
    assert_eq!(line.subject, Subject::IterationRewind);
    assert_eq!(line.pass, PASS_NAME);
    assert_eq!(line.function, Some(FunctionId::new(0)));
    line
}

fn flag_of_first_loop(program: &HirProgram, index: usize) -> bool {
    let HirStmtKind::While(w) = &program.functions[0].body.stmts[index].kind else {
        panic!("the statement is a `while`");
    };
    w.meta.arena_per_iteration
}

#[test]
fn test_journal_confined_loop_files_the_first_allocation() {
    let body = vec![declare(BODY_LOCAL, Some(arena_alloc()))];
    let mut program = program_of(vec![while_over(body)]);
    let line = only(journalled(&mut program));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::ArenaStorageConfinedToIteration)
    );
    assert_eq!(line.node, Some(HirNodeId::new(ALLOC_NODE)));
}

#[test]
fn test_journal_store_to_an_outer_local_names_the_route_and_the_store() {
    let outer = declare(OUTER_LOCAL, None);
    let smuggle = store_alloc_into(HirLValue::Local(LocalId::new(OUTER_LOCAL)));
    let mut program = program_of(vec![outer, while_over(vec![smuggle])]);
    let line = only(journalled(&mut program));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::ArenaValueOutlivesIteration)
    );
    assert_eq!(line.node, Some(HirNodeId::new(ESCAPE_NODE)));
    assert!(line.detail.contains("outer local"), "{}", line.detail);
}

#[test]
fn test_journal_returned_arena_value_names_the_exit() {
    let returned = HirStmt::new(HirStmtKind::Return(Some(arena_alloc())), span());
    let mut program = program_of(vec![while_over(vec![returned])]);
    let line = only(journalled(&mut program));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::ArenaValueOutlivesIteration)
    );
    assert!(line.detail.contains("`return`"), "{}", line.detail);
}

#[test]
fn test_journal_loop_that_bumps_nothing_files_nothing() {
    let mut program = program_of(vec![while_over(vec![])]);
    assert!(journalled(&mut program).is_empty());
}

#[test]
fn test_journal_each_loop_files_its_own_line() {
    let inner = while_over(vec![declare(BODY_LOCAL, Some(arena_alloc_at(ALLOC_NODE)))]);
    let outer_body = vec![
        declare(OUTER_LOCAL, Some(arena_alloc_at(OUTER_ALLOC_NODE))),
        inner,
    ];
    let mut program = program_of(vec![while_over(outer_body)]);
    let log = journalled(&mut program);
    assert_eq!(
        log.len(),
        2,
        "the outer and the inner loop each file: {log:?}"
    );
    let anchors: Vec<Option<HirNodeId>> = log.iter().map(|line| line.node).collect();
    assert_eq!(
        anchors,
        vec![
            Some(HirNodeId::new(OUTER_ALLOC_NODE)),
            Some(HirNodeId::new(ALLOC_NODE)),
        ],
        "the outer loop's line anchors at its allocation, the inner loop's at its own"
    );
    for line in &log {
        assert_eq!(
            line.outcome,
            Outcome::Applied(Reason::ArenaStorageConfinedToIteration)
        );
        assert_eq!(line.subject, Subject::IterationRewind);
        assert_eq!(line.function, Some(FunctionId::new(0)));
    }
}

/// The stamp is the same with a recorder open or not.
#[test]
fn test_journal_stamp_is_unchanged_by_recording() {
    let fixture = || {
        let body = vec![declare(BODY_LOCAL, Some(arena_alloc()))];
        program_of(vec![while_over(body)])
    };
    let mut silent = fixture();
    compute(&mut silent);
    let mut recorded = fixture();
    let log = journalled(&mut recorded);

    assert_eq!(log.len(), 1);
    assert_eq!(
        flag_of_first_loop(&silent, 0),
        flag_of_first_loop(&recorded, 0)
    );
    assert!(flag_of_first_loop(&silent, 0));
}
