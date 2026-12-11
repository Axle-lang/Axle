//! The shapes the walk describes to the kernel builder, read back through the
//! predecessor lists and exits the builder produced.
//!
//! Each asserts an *edge*, because an edge is what the walk is responsible for.
//! In a must-analysis a missing predecessor is a missing `meet`, which makes the
//! state at that node *more precise* and so proves more — the direction of the
//! error is toward eliding a check nothing bounds.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ops::{ArithOp, IncDecOp};
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource, RangeSignedness};

use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirExpr, HirExprKind, HirIncDecExpr, HirLValue, HirRangeBinary,
};
use axle_hir::stmt::{
    HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirIfStmt, HirLoopMeta, HirStmt,
    HirStmtKind, HirWhileStmt,
};

use super::*;

fn sp() -> Span {
    Span::new(0, 1)
}

fn lit(n: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::IntLiteral(n),
    )
}

fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, sp())
}

fn expr_stmt() -> HirStmt {
    stmt(HirStmtKind::Expression(lit(0)))
}

/// A `while (1) { <body> }`.
fn while_of(body: Vec<HirStmt>) -> HirStmt {
    stmt(HirStmtKind::While(HirWhileStmt {
        condition: lit(1),
        body: HirBlock::new(body, sp()),
        bounds_prechecks: Vec::new(),
        meta: HirLoopMeta::default(),
    }))
}

/// A `for (; 1; <update>) { <body> }`.
fn for_loop_of(update: Option<HirExpr>, body: Vec<HirStmt>) -> HirStmt {
    stmt(HirStmtKind::ForLoop(HirForLoopStmt {
        init: None,
        condition: Some(lit(1)),
        update,
        body: HirBlock::new(body, sp()),
        bounds_prechecks: Vec::new(),
        meta: HirLoopMeta::default(),
    }))
}

/// A `do { <body> } while (1)`.
fn do_while_of(body: Vec<HirStmt>) -> HirStmt {
    stmt(HirStmtKind::DoWhile(HirDoWhileStmt {
        body: HirBlock::new(body, sp()),
        condition: lit(1),
        meta: HirLoopMeta::default(),
    }))
}

/// A `for v of <iterable> { <body> }`.
fn for_of_of(iterable: HirExpr, binding: u32, body: Vec<HirStmt>) -> HirStmt {
    stmt(HirStmtKind::ForOf(HirForOfStmt {
        pattern: HirForPattern::Identifier(LocalId::new(binding)),
        iterable,
        body: HirBlock::new(body, sp()),
        bounds_prechecks: Vec::new(),
        has_outer_continue: false,
        meta: HirLoopMeta::default(),
    }))
}

/// A `lo..hi` / `lo..=hi` range expression.
fn range(lo: HirExpr, hi: HirExpr, inclusive: bool) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::RangeBinary(HirRangeBinary {
            inclusive,
            lo: Box::new(lo),
            hi: Box::new(hi),
            signedness: RangeSignedness::default(),
        }),
    )
}

/// An `if (1) { <then> }` with no else arm.
fn if_of(then_block: Vec<HirStmt>) -> HirStmt {
    stmt(HirStmtKind::If(HirIfStmt {
        condition: lit(1),
        then_block: HirBlock::new(then_block, sp()),
        else_arm: None,
    }))
}

/// Build `body` with no size context and hand back the walker.
fn build(body: Vec<HirStmt>) -> Cfg<'static> {
    let mut cfg = Cfg::new_build(None, None);
    let mut block = HirBlock::new(body, sp());
    cfg.walk(&mut block);
    cfg
}

/// The latch is what makes a loop a loop: without it `back_edge_targets` never
/// sees the header, nothing widens there, and the bound established before the
/// loop is read as holding on every iteration.
#[test]
fn test_cfg_while_wires_the_latch_from_the_body_back_to_the_header() {
    let cfg = build(vec![while_of(vec![expr_stmt()])]);
    assert!(!cfg.bailed());
    assert!(
        cfg.preds()[0].iter().any(|&p| p > 0),
        "the loop header must have a predecessor from inside its own body"
    );
}

/// A `break` leaves with the guard still **true**, so its edge reaches the exit
/// join without passing the node that assumes the guard false. Landing on that
/// node instead would carry `¬c` on a path where `c` held.
#[test]
fn test_cfg_break_reaches_the_exit_join_and_not_the_guard_false_node() {
    let cfg = build(vec![while_of(vec![stmt(HirStmtKind::Break)])]);
    assert!(!cfg.bailed());
    // header 0 → guard_false 1 → exit_join 2, and header 0 → guard_true 3.
    let preds = cfg.preds();
    assert!(preds[2].contains(&3), "the break reaches the exit join");
    assert!(
        !preds[1].contains(&3),
        "the break must not inherit guard-false"
    );
}

/// A `continue` re-enters the loop at its header, which is where the latch also
/// lands — so the header stays the single widening point of the loop.
#[test]
fn test_cfg_continue_reaches_the_loop_header() {
    let cfg = build(vec![while_of(vec![stmt(HirStmtKind::Continue)])]);
    assert!(!cfg.bailed());
    assert!(
        cfg.preds()[0].contains(&3),
        "the continue reaches the header"
    );
}

/// A statement after a `return` is not reached, so no node is minted for it. A
/// node with no predecessors is read as the function entry by the forward
/// solver, so giving unreachable code one asserts the entry's facts on a path
/// no execution takes — and then proves index bounds from them.
#[test]
fn test_cfg_code_after_a_return_mints_no_node() {
    let cfg = build(vec![stmt(HirStmtKind::Return(None)), expr_stmt()]);
    assert!(!cfg.bailed());
    assert_eq!(cfg.preds().len(), 1, "unreachable code contributes no node");
    assert_eq!(cfg.exits(), &[0], "the return is the function's only exit");
}

/// An `if` with no `else` falls through on the guard-false assumption, so the
/// statement after it joins the then-arm's tail with that assume-node — the
/// negation is carried, not discarded.
#[test]
fn test_cfg_if_without_else_joins_the_then_arm_with_the_guard_false_assume() {
    let cfg = build(vec![if_of(vec![expr_stmt()]), expr_stmt()]);
    assert!(!cfg.bailed());
    // cond 0, assume-true 1, then-arm 2, assume-false 3, the statement after 4.
    assert_eq!(
        cfg.preds()[4],
        vec![2, 3],
        "the join sees the then-arm and the guard-false fall-through"
    );
}

/// `break` / `continue` outside any loop has no target — the builder refuses
/// rather than dropping the edge, so the function bails.
#[test]
fn test_cfg_jump_outside_any_loop_bails() {
    for kind in [HirStmtKind::Break, HirStmtKind::Continue] {
        let cfg = build(vec![stmt(kind)]);
        assert!(cfg.bailed(), "a jump with no loop to land in keeps checks");
    }
}

/// A construct the walk does not model still bails — the refused set must stay
/// narrow. `defer` is refused on principle (its body runs at scope exit, under a
/// state the enclosing walk does not describe), so it stands in for the forms no
/// CFG shape will model.
#[test]
fn test_cfg_still_bails_on_an_unmodelled_construct() {
    let cfg = build(vec![stmt(HirStmtKind::Defer(Box::new(expr_stmt())))]);
    assert!(cfg.bailed(), "an unmodelled construct keeps every check");
}

/// A `for (init; cond; update)` runs its update on the way back to the header,
/// so the latch must reach the header through the update node — never straight
/// from the body. That edge is what makes the header a widening point; without
/// it the loop reads as straight-line code.
#[test]
fn test_cfg_forloop_wires_the_latch_back_to_the_header() {
    let cfg = build(vec![for_loop_of(Some(lit(0)), vec![expr_stmt()])]);
    assert!(!cfg.bailed());
    assert!(
        cfg.preds()[0].iter().any(|&p| p > 0),
        "the for-header must have a predecessor from the update inside the loop"
    );
}

/// A `continue` in a `for` body runs the update before the latch, so the header
/// is re-entered through an update node and not straight from the `continue` —
/// otherwise the counter would re-test at its pre-increment value. The update
/// node the `continue` mints carries the body's guard-true node as its
/// predecessor, and the header's latch comes from it.
#[test]
fn test_cfg_forloop_continue_runs_the_update_before_the_latch() {
    let cfg = build(vec![for_loop_of(
        Some(lit(0)),
        vec![stmt(HirStmtKind::Continue)],
    )]);
    assert!(!cfg.bailed());
    // header 0, guard_false 1, exit_join 2, guard_true 3, update 4.
    let preds = cfg.preds();
    assert_eq!(
        preds[0],
        vec![4],
        "the header's latch comes from the update the continue ran, not the guard"
    );
    assert!(
        preds[4].contains(&3),
        "the update node is reached from the body (the guard-true node)"
    );
}

/// `do { body } while (cond)` runs the body before the condition, so the header
/// is a post-test: reached from the body's latch *and* from a `pre` node that
/// keeps the first-iteration entry path, so the guard-true is never read on the
/// iteration that did not test the condition.
#[test]
fn test_cfg_dowhile_wires_the_latch_and_the_entry_path() {
    let cfg = build(vec![do_while_of(vec![expr_stmt()])]);
    assert!(!cfg.bailed());
    // pre 0, header 1, guard_false 2, exit_join 3, guard_true 4, body 5.
    let preds = cfg.preds();
    assert!(
        preds[1].contains(&0),
        "the header is reached from the pre node"
    );
    assert!(
        preds[1].iter().any(|&p| p > 1),
        "the header must be re-entered from the loop body (the latch)"
    );
    assert!(
        preds[5].contains(&0) && preds[5].contains(&4),
        "the body's first node is reached from the entry path AND the guard"
    );
}

/// A `for v of lo..hi` bounds `v` to `[lo, hi)` on the header's guard-true, so
/// the loop shape alone seeds the induction-variable relation an access needs.
#[test]
fn test_cfg_forof_range_seeds_the_induction_bounds() {
    let cfg = build(vec![for_of_of(range(lit(0), local(3), false), 1, vec![])]);
    assert!(!cfg.bailed());
    assert!(
        cfg.preds()[0].iter().any(|&p| p > 0),
        "the for-of header must have a predecessor from the loop body's latch"
    );
    assert!(
        assumed_edge_count(&cfg) >= 2,
        "the range guard seeds the floor `0 <= v` and the ceiling `v < hi`"
    );
}

/// A `for v of lo..hi` whose body rebinds `v` seeds no range bound: the written
/// value is one the range no longer controls, so `v < hi` would be a fact the
/// running loop does not hold.
#[test]
fn test_cfg_forof_range_guard_is_dropped_when_the_body_rebinds_the_binding() {
    let rebind = stmt(HirStmtKind::Expression(HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::IncDec(HirIncDecExpr {
            exactness: Default::default(),
            target: HirLValue::Local(LocalId::new(1)),
            op: IncDecOp::PostInc,
        }),
    )));
    let cfg = build(vec![for_of_of(
        range(lit(0), local(3), false),
        1,
        vec![rebind],
    )]);
    assert!(!cfg.bailed());
    assert_eq!(
        assumed_edge_count(&cfg),
        0,
        "a rebound induction variable carries no range bound"
    );
}

fn local(id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::Local(LocalId::new(id)),
    )
}

/// `local(1)[<index>] = <value>`, the access carrying `check` and `len_source`.
fn store_through(
    index: HirExpr,
    value: HirExpr,
    check: BoundsCheckPolicy,
    len_source: HirLenSource,
) -> HirStmt {
    let target = HirLValue::Index {
        receiver: Box::new(local(1)),
        idx: Box::new(index),
        idx_signedness: Default::default(),
        check: Stamped::synthesised_with(check),
        len_source,
        bytes: Default::default(),
    };
    let assign = HirAssignExpr {
        target,
        value: Box::new(value),
    };
    stmt(HirStmtKind::Expression(HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::Assign(assign),
    )))
}

fn assumed_edge_count(cfg: &Cfg) -> usize {
    cfg.payloads().iter().map(|p| p.assume.len()).sum()
}

/// The update `arr[<index>] = 0` as an expression, so a `for`'s only index
/// access sits in its update.
fn store_expr(index: HirExpr) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Index {
                receiver: Box::new(local(1)),
                idx: Box::new(index),
                idx_signedness: Default::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Header,
                bytes: Default::default(),
            },
            value: Box::new(lit(0)),
        }),
    )
}

/// The `check` policy of the index access inside `block`'s first `for` update.
fn update_check(block: &HirBlock) -> BoundsCheckPolicy {
    let HirStmtKind::ForLoop(f) = &block.stmts[0].kind else {
        panic!("the first statement must be the `for` loop");
    };
    let update = f.update.as_ref().expect("the loop must have an update");
    let HirExprKind::Assign(a) = &update.kind else {
        panic!("the update must be an assignment");
    };
    let HirLValue::Index { check, .. } = &a.target else {
        panic!("the assignment must target an index");
    };
    check.value
}

/// A `for (; 1; arr[<index>] = 0) { if (1) { continue; } }`: the update is
/// reached twice, from the `continue`'s own node and from the fall-through
/// latch, so one source access carries two visits. The body must *also* fall
/// through — a body that only `continue`s wires no latch, and the update is
/// then on a single path with a single visit.
fn for_update_reached_twice(index: HirExpr) -> HirStmt {
    for_loop_of(
        Some(store_expr(index)),
        vec![if_of(vec![stmt(HirStmtKind::Continue)])],
    )
}

/// The stamp must flip the guard of an access in a `for` update **on the real
/// node**. The `continue`'s arm and the fall-through latch reach the source
/// twice, so the walk records it more than once; the write must land on the real
/// update, never on a per-visit copy that would take it nowhere.
#[test]
fn test_cfg_stamp_elides_an_access_in_a_for_update() {
    let mut block = HirBlock::new(vec![for_update_reached_twice(local(2))], sp());
    let mut cfg = Cfg::new_build(None, None);
    cfg.walk(&mut block);
    assert!(!cfg.bailed());
    assert!(
        cfg.accesses().len() >= 2,
        "the update is walked on the latch and again on the continue"
    );

    // Proven on every visit: the conjunction holds, so the node is elidable.
    let all: HashSet<usize> = cfg.accesses().iter().map(|r| r.seq).collect();
    cfg.begin_stamp(all);
    cfg.walk(&mut block);

    assert_eq!(update_check(&block), BoundsCheckPolicy::Elided);
}

/// With one visit left unproven the guard must survive. The same source node is
/// reached by more than one path, and a single proof is not a proof of them all:
/// a last-writer-wins stamp would elide here — the guard dropped on the path
/// that proved nothing.
#[test]
fn test_cfg_stamp_keeps_a_for_update_access_when_one_visit_is_unproven() {
    let mut block = HirBlock::new(vec![for_update_reached_twice(local(2))], sp());
    let mut cfg = Cfg::new_build(None, None);
    cfg.walk(&mut block);
    assert!(!cfg.bailed());

    let mut elide: Vec<usize> = cfg.accesses().iter().map(|r| r.seq).collect();
    assert!(
        elide.len() >= 2,
        "the update carries one visit per path it is reached by"
    );
    elide.pop();
    cfg.begin_stamp(elide.into_iter().collect());
    cfg.walk(&mut block);

    assert_eq!(update_check(&block), BoundsCheckPolicy::Checked);
}

/// Falling through a guard that traps is what shows `0 <= index < length`: the
/// node carries the floor and the strict ceiling for whatever follows it.
#[test]
fn test_cfg_checked_access_with_a_length_assumes_the_floor_and_the_ceiling() {
    for len_source in [HirLenSource::Header, HirLenSource::Const(8)] {
        let store = store_through(local(2), lit(0), BoundsCheckPolicy::Checked, len_source);
        let cfg = build(vec![store]);
        assert_eq!(assumed_edge_count(&cfg), 2, "{len_source:?}");
    }
}

/// An access with no trap proves nothing by falling through: an elided or
/// waived one never compared the index, and a receiver with no length has no
/// guard to emit.
#[test]
fn test_cfg_access_without_a_trap_assumes_nothing() {
    let cases = [
        (BoundsCheckPolicy::Elided, HirLenSource::Header),
        (BoundsCheckPolicy::Waived, HirLenSource::Header),
        (BoundsCheckPolicy::Checked, HirLenSource::Unknown),
    ];
    for (check, len_source) in cases {
        let cfg = build(vec![store_through(local(2), lit(0), check, len_source)]);
        assert_eq!(assumed_edge_count(&cfg), 0, "{check:?} {len_source:?}");
    }
}

/// The assume set is applied after the node's kills, so a node that rewrites the
/// index would describe the new value as the one the guard compared.
#[test]
fn test_cfg_access_in_a_node_that_rewrites_its_index_assumes_nothing() {
    let step = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::IncDec(HirIncDecExpr {
            exactness: Default::default(),
            target: HirLValue::Local(LocalId::new(2)),
            op: IncDecOp::PostInc,
        }),
    );
    let store = store_through(
        local(2),
        step,
        BoundsCheckPolicy::Checked,
        HirLenSource::Header,
    );
    assert_eq!(assumed_edge_count(&build(vec![store])), 0);
}

/// `base + off` can wrap in the index width, and the sum the guard compared is
/// then not the binding's value; only the bare binding is related to the length.
#[test]
fn test_cfg_access_through_an_offset_index_assumes_nothing() {
    let offset = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Add,
            lhs: Box::new(local(2)),
            rhs: Box::new(lit(1)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }),
    );
    let store = store_through(
        offset,
        lit(0),
        BoundsCheckPolicy::Checked,
        HirLenSource::Header,
    );
    assert_eq!(assumed_edge_count(&build(vec![store])), 0);
}

/// A node holding a field barrier — here an escaping `&x` — may rewrite a key an
/// edge names *after* the access ran, and the assume set would then re-assert a
/// relation over the rewrite. The barrier is asked of the node, so the whole set
/// goes, not the one edge whose key happened to move.
#[test]
fn test_cfg_access_in_a_node_with_a_field_barrier_assumes_nothing() {
    let escaped = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::AddrOf(Box::new(local(3))),
    );
    let store = store_through(
        local(2),
        escaped,
        BoundsCheckPolicy::Checked,
        HirLenSource::Header,
    );
    assert_eq!(assumed_edge_count(&build(vec![store])), 0);
}
