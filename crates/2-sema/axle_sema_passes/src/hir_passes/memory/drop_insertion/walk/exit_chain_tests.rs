//! What each exit writes, read as one line: which release, which copy of the
//! user's cleanup code, and on which side of the `try` being left.
//!
//! The walk is stopped by hand at the point an exit is taken, so a case names
//! the frames around it and nothing else.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
use crate::hir_passes::memory::drop_insertion::test_support::Fixture;
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::TryFrame;

/// Two bindings of the frame, numbered away from the temps the walk mints.
const OUTER: LocalId = LocalId::new(70);
const INNER: LocalId = LocalId::new(71);

fn sp() -> Span {
    Span::new(0, 1)
}

fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, sp())
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, sp())
}

/// A statement the trace shows as `mark n`.
fn mark(n: i64) -> HirStmt {
    stmt(HirStmtKind::Expression(HirExpr::new(
        HirNodeId::new(100),
        sp(),
        HirType::I32,
        HirExprKind::IntLiteral(n.into()),
    )))
}

/// A statement that may raise.
fn call() -> HirStmt {
    stmt(HirStmtKind::Expression(HirExpr::new(
        HirNodeId::new(200),
        sp(),
        HirType::Unit,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![],
            callee_span: sp(),
            effect: CallEffect::default(),
        }),
    )))
}

fn trace(stmts: &[HirStmt]) -> String {
    stmts.iter().map(shown).collect::<Vec<_>>().join(" ")
}

fn shown(stmt: &HirStmt) -> String {
    match &stmt.kind {
        HirStmtKind::Expression(e) => match &e.kind {
            HirExprKind::IntLiteral(n) => format!("mark{n}"),
            HirExprKind::Call(_) => "call".to_string(),
            HirExprKind::RefcountDec { inner, .. } => match inner.kind {
                HirExprKind::Local(local) => format!("drop{}", local.0),
                _ => "drop?".to_string(),
            },
            _ => "expr?".to_string(),
        },
        HirStmtKind::Return(_) => "return".to_string(),
        HirStmtKind::Break => "break".to_string(),
        HirStmtKind::Continue => "continue".to_string(),
        HirStmtKind::Block(b) => format!("{{{}}}", trace(&b.stmts)),
        HirStmtKind::LeaveTry(b) => format!("leave[{}]", trace(&b.stmts)),
        _ => "stmt?".to_string(),
    }
}

/// One thing the walk enters or registers on its way to the exit.
// A handful of values per case: a box would only obscure the cases.
#[allow(clippy::large_enum_variant)]
enum Around {
    Scope,
    Loop,
    Owns(LocalId),
    Defers(HirStmt),
    Try,
    TryFinally(Vec<HirStmt>),
}

fn reach(fx: &mut Fixture, around: Vec<Around>) -> Walker<'_> {
    let mut w = fx.walker();
    for step in around {
        match step {
            Around::Scope => {
                w.exits.open().expect("a serial is available");
            }
            Around::Loop => w.exits.enter_loop(),
            Around::Owns(local) => {
                w.local_tys
                    .insert(local, HirType::HeapShared(Box::new(HirType::I32)));
                w.register_cleanup(local);
            }
            Around::Defers(body) => w
                .exits
                .register(CleanupEntry::Defer(Box::new(body)))
                .expect("a scope is open"),
            Around::Try => w.exits.enter_handler(TryFrame::open(&[], None)),
            Around::TryFinally(body) => w
                .exits
                .enter_handler(TryFrame::open(&[], Some(&block(body)))),
        }
    }
    w
}

fn returned_sparing(w: &mut Walker<'_>, spared: &[LocalId]) -> String {
    let chain = w.return_chain(&spared.iter().copied().collect::<HashSet<_>>());
    let mut out = Vec::new();
    w.leave(chain, HirStmtKind::Return(None), sp(), &mut out);
    trace(&out)
}

/// The exit a `return` writes from inside `around`.
fn returned(around: Vec<Around>) -> String {
    let mut fx = Fixture::new();
    let traced = returned_sparing(&mut reach(&mut fx, around), &[]);
    assert!(fx.errors.is_empty(), "{:?}", fx.errors);
    traced
}

/// The exit a loop jump writes from inside `around`.
fn jumped(around: Vec<Around>, jump: HirStmtKind) -> String {
    let mut fx = Fixture::new();
    let mut out = Vec::new();
    reach(&mut fx, around).leave_loop_by(jump, sp(), &mut out);
    assert!(fx.errors.is_empty(), "{:?}", fx.errors);
    trace(&out)
}

/// What each raising site of the copies releases, as lists of locals.
fn owed_by_raising_sites(fx: &Fixture) -> Vec<String> {
    let mut owed: Vec<String> = fx
        .unwind_stamps
        .values()
        .map(|cleanups| trace(&cleanups.stmts))
        .collect();
    owed.sort();
    owed
}

/// A release raises nothing, so a `try` with no `finally` needs no statement
/// to be left.
#[test]
fn test_return_with_releases_only_leaves_no_try_explicitly() {
    use Around::*;
    assert_eq!(
        returned(vec![Scope, Owns(OUTER), Try, Scope, Owns(INNER)]),
        "drop71 drop70 return"
    );
}

/// The `finally` may read what is declared around its `try`, so those releases
/// follow it; what the body owns is gone before it, as at the body's end.
#[test]
fn test_return_across_a_finally_releases_the_locals_around_it_afterwards() {
    use Around::*;
    assert_eq!(
        returned(vec![
            Scope,
            Owns(OUTER),
            TryFinally(vec![mark(7)]),
            Scope,
            Owns(INNER)
        ]),
        "drop71 leave[{mark7} drop70 return]"
    );
}

#[test]
fn test_return_across_two_finallies_nests_the_exits_innermost_first() {
    use Around::*;
    assert_eq!(
        returned(vec![
            Scope,
            TryFinally(vec![mark(1)]),
            Scope,
            Owns(OUTER),
            TryFinally(vec![mark(2)]),
            Scope
        ]),
        "leave[{mark2} drop70 leave[{mark1} return]]"
    );
}

/// The `finally` replaces the `return` it interrupts, and its own `return`
/// releases what the first one had not reached.
#[test]
fn test_return_across_a_finally_that_returns_is_replaced_by_it() {
    use Around::*;
    assert_eq!(
        returned(vec![
            Scope,
            Owns(OUTER),
            TryFinally(vec![stmt(HirStmtKind::Return(None))]),
            Scope
        ]),
        "leave[{drop70 return}]"
    );
}

/// A `defer` registered in the body runs inside the `try`: its raise is the
/// body's.
#[test]
fn test_return_runs_a_defer_of_the_body_inside_the_try() {
    use Around::*;
    assert_eq!(
        returned(vec![Scope, Try, Scope, Defers(mark(3))]),
        "mark3 return"
    );
}

/// One registered around the `try` runs outside it, `finally` or not.
#[test]
fn test_return_runs_a_defer_around_the_try_outside_it() {
    use Around::*;
    assert_eq!(
        returned(vec![Scope, Defers(mark(3)), Try, Scope]),
        "leave[mark3 return]"
    );
}

#[test]
fn test_return_runs_defers_and_releases_last_registered_first() {
    use Around::*;
    assert_eq!(
        returned(vec![
            Scope,
            Owns(OUTER),
            Defers(mark(1)),
            Owns(INNER),
            Defers(mark(2))
        ]),
        "mark2 drop71 mark1 drop70 return"
    );
}

/// A `defer` that returns is the exit: what was registered before it is
/// released by its own `return`, once.
#[test]
fn test_return_with_a_defer_that_returns_still_releases_what_came_before_it() {
    use Around::*;
    assert_eq!(
        returned(vec![
            Scope,
            Owns(OUTER),
            Defers(stmt(HirStmtKind::Return(None))),
            Owns(INNER)
        ]),
        "drop71 drop70 return"
    );
}

/// The jump leaves the `try` the loop body holds, and not what is around the
/// loop.
#[test]
fn test_break_across_a_try_in_the_loop_runs_its_finally_and_stops_at_the_loop() {
    use Around::*;
    let around = || {
        vec![
            Scope,
            Owns(OUTER),
            Loop,
            Scope,
            Owns(INNER),
            TryFinally(vec![mark(7)]),
            Scope,
        ]
    };
    assert_eq!(
        jumped(around(), HirStmtKind::Break),
        "leave[{mark7} drop71 break]"
    );
    assert_eq!(
        jumped(around(), HirStmtKind::Continue),
        "leave[{mark7} drop71 continue]"
    );
}

#[test]
fn test_break_of_a_loop_inside_a_try_does_not_leave_the_try() {
    use Around::*;
    assert_eq!(
        jumped(
            vec![
                Scope,
                TryFinally(vec![mark(7)]),
                Scope,
                Loop,
                Scope,
                Owns(INNER)
            ],
            HirStmtKind::Break
        ),
        "drop71 break"
    );
}

/// A `break` in a `finally` crossed by a `return` jumps out of the loop around
/// the `try`, and the `return` is given up.
#[test]
fn test_return_across_a_finally_that_breaks_goes_on_after_the_loop() {
    use Around::*;
    assert_eq!(
        returned(vec![
            Scope,
            Owns(OUTER),
            Loop,
            Scope,
            Owns(INNER),
            TryFinally(vec![stmt(HirStmtKind::Break)]),
            Scope
        ]),
        "leave[{drop71 break}]"
    );
}

/// The walk goes on from where the exit was taken: a second exit from the same
/// point writes the same thing.
#[test]
fn test_leave_puts_the_walk_back_where_the_exit_was_taken() {
    use Around::*;
    let mut fx = Fixture::new();
    let mut w = reach(
        &mut fx,
        vec![
            Scope,
            Owns(OUTER),
            Defers(mark(1)),
            TryFinally(vec![mark(2)]),
            Scope,
            Owns(INNER),
        ],
    );
    let first = returned_sparing(&mut w, &[]);
    assert_eq!(first, "drop71 leave[{mark2} mark1 drop70 return]");
    assert_eq!(returned_sparing(&mut w, &[]), first);
    assert_eq!(w.exits.depth(), 2);
    assert!(w.exits.is_under_handler());
}

/// Each copy is a program point of its own.
#[test]
fn test_two_exits_give_their_copies_distinct_node_ids() {
    use Around::*;
    let mut fx = Fixture::new();
    let mut w = reach(&mut fx, vec![Scope, Owns(OUTER), Defers(call())]);
    returned_sparing(&mut w, &[]);
    returned_sparing(&mut w, &[]);
    assert_eq!(owed_by_raising_sites(&fx), ["drop70", "drop70"]);
}

/// The value keeps `OUTER` alive as long as the exit completes. A `finally`
/// that raises gives the value up, so its edge releases what it held.
#[test]
fn test_a_finally_that_raises_releases_what_the_value_kept_alive() {
    use Around::*;
    let mut fx = Fixture::new();
    let traced = returned_sparing(
        &mut reach(
            &mut fx,
            vec![Scope, TryFinally(vec![call()]), Scope, Owns(OUTER)],
        ),
        &[OUTER],
    );
    assert_eq!(traced, "leave[{call} return]");
    assert_eq!(owed_by_raising_sites(&fx), ["drop70"]);
}

/// The same for a `finally` that returns: nobody receives the first value.
#[test]
fn test_a_finally_that_returns_releases_what_the_value_kept_alive() {
    use Around::*;
    let mut fx = Fixture::new();
    let traced = returned_sparing(
        &mut reach(
            &mut fx,
            vec![
                Scope,
                TryFinally(vec![stmt(HirStmtKind::Return(None))]),
                Scope,
                Owns(OUTER),
            ],
        ),
        &[OUTER],
    );
    assert_eq!(traced, "leave[{drop70 return}]");
}

/// A `defer` raising on an exit leaves the earlier ones to run on its edge,
/// ahead of the releases below them.
#[test]
fn test_a_defer_that_raises_on_a_return_still_runs_the_earlier_ones() {
    use Around::*;
    let mut fx = Fixture::new();
    returned_sparing(
        &mut reach(
            &mut fx,
            vec![Scope, Owns(OUTER), Defers(mark(1)), Defers(call())],
        ),
        &[],
    );
    assert_eq!(owed_by_raising_sites(&fx), ["mark1 drop70"]);
}

/// `f()`, a call handing back a counted object.
fn made_here() -> HirExpr {
    let HirStmtKind::Expression(mut made) = call().kind else {
        unreachable!("`call` builds an expression statement");
    };
    made.id = HirNodeId::new(300);
    made.ty = HirType::HeapShared(Box::new(HirType::I32));
    made
}

fn read_of(local: LocalId) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(301),
        sp(),
        HirType::HeapShared(Box::new(HirType::I32)),
        HirExprKind::Local(local),
    )
}

/// What `return value;` leaves to the edges of the user code it crosses.
fn owed_when_returning(value: HirExpr, around: Vec<Around>) -> Vec<String> {
    let mut fx = Fixture::new();
    let mut out = Vec::new();
    reach(&mut fx, around).handle_return(Some(value), sp(), &mut out);
    assert!(fx.errors.is_empty(), "{:?}", fx.errors);
    fx.unwind_stamps.remove(&HirNodeId::new(300));
    owed_by_raising_sites(&fx)
}

/// Nobody else names what the `return` just made, so the `defer` that raises
/// over it releases it, ahead of the binding around. The other copy of the
/// `defer` runs when the call making the value raises: there is no value yet.
#[test]
fn test_a_defer_that_raises_over_a_return_releases_the_value_made_for_it() {
    use Around::*;
    let owed = owed_when_returning(made_here(), vec![Scope, Owns(OUTER), Defers(call())]);
    assert_eq!(owed, ["drop0 drop70", "drop70"]);
}

#[test]
fn test_a_finally_that_raises_over_a_return_releases_the_value_made_for_it() {
    use Around::*;
    let owed = owed_when_returning(made_here(), vec![Scope, TryFinally(vec![call()]), Scope]);
    assert_eq!(owed.len(), 1);
    assert!(owed[0].starts_with("drop"), "{owed:?}");
}

/// The returned binding is released by its own entry: the temp that reads it
/// must not release it a second time.
#[test]
fn test_a_defer_that_raises_over_a_returned_binding_releases_it_once() {
    use Around::*;
    let owed = owed_when_returning(read_of(OUTER), vec![Scope, Owns(OUTER), Defers(call())]);
    assert_eq!(owed, ["drop70"]);
}

/// The temp owes nothing once the exit is written: a second exit taken after it
/// releases only what the frame holds.
#[test]
fn test_a_value_made_for_a_return_is_owed_by_that_exit_alone() {
    use Around::*;
    let mut fx = Fixture::new();
    let mut w = reach(&mut fx, vec![Scope, Owns(OUTER), Defers(call())]);
    w.handle_return(Some(made_here()), sp(), &mut Vec::new());
    assert_eq!(returned_sparing(&mut w, &[]), "call drop70 return");
}
