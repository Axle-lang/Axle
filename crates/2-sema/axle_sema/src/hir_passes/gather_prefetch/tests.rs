//! Recognition and — more importantly — refusal.
//!
//! A hint costs an instruction per iteration on the path where it does not pay,
//! so every refusal below asserts the body came back *exactly* as it went in.
//! The recognition half asserts the emitted shape, because the pass has no stamp
//! to check: the rewritten HIR is the only witness there is.

use super::*;
use axle_diagnostics::Span;
use axle_hir::{ArraySize, HirForOfStmt, HirForPattern, HirFunction, HirNodeId, HirRangeBinary};

/// The loop's induction variable.
const IND: u32 = 0;
/// The table gathered from, and the array its indices come out of.
const TABLE: u32 = 1;
const INDEX: u32 = 2;

fn sp() -> Span {
    Span::new(0, 1)
}

fn ex(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
}

fn arr(elem: HirType) -> HirType {
    HirType::Array {
        elem: Box::new(elem),
        size: ArraySize::Dynamic,
    }
}

fn local(id: u32, ty: HirType) -> HirExpr {
    ex(ty, HirExprKind::Local(LocalId::new(id)))
}

fn index(recv: HirExpr, idx: HirExpr, elem: HirType) -> HirExpr {
    ex(
        elem,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(recv),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::Checked,
            len_source: HirLenSource::Unknown,
        }),
    )
}

/// `table[index[i]]` — the gather, with both element types configurable so a
/// refusal can change exactly one thing.
fn gather(table_elem: HirType, index_elem: HirType) -> HirExpr {
    let inner = index(
        local(INDEX, arr(index_elem.clone())),
        local(IND, HirType::I64),
        index_elem,
    );
    index(local(TABLE, arr(table_elem.clone())), inner, table_elem)
}

/// A `for (i of 0..n)` whose body is one statement.
fn loop_over(body_expr: HirExpr) -> HirStmt {
    let range = ex(
        HirType::I64,
        HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(ex(HirType::I64, HirExprKind::IntLiteral(0))),
            hi: Box::new(ex(HirType::I64, HirExprKind::IntLiteral(1000))),
            signedness: Default::default(),
        }),
    );
    HirStmt::new(
        HirStmtKind::ForOf(HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(IND)),
            iterable: range,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(body_expr), sp())],
                sp(),
            ),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        }),
        sp(),
    )
}

/// Run the pass over a function whose body is `stmts`, and answer the loop body
/// it left behind.
fn rewritten(stmts: Vec<HirStmt>) -> Vec<HirStmt> {
    let mut program = HirProgram::default();
    program.functions.push(HirFunction {
        id: axle_hir::FunctionId::new(0),
        name: "main".into(),
        body: HirBlock::new(stmts, sp()),
        ..Default::default()
    });
    run(&mut program);
    match &program.functions[0].body.stmts[0].kind {
        HirStmtKind::ForOf(fo) => fo.body.stmts.clone(),
        other => panic!("the fixture's first statement is the loop: {other:?}"),
    }
}

fn is_hint(st: &HirStmt) -> bool {
    matches!(
        &st.kind,
        HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::Prefetch(_))
    )
}

/// Asserts the loop body came back with the one statement it went in with.
fn refused(body_expr: HirExpr) {
    let out = rewritten(vec![loop_over(body_expr)]);
    assert_eq!(
        out.len(),
        1,
        "the body must be left exactly as it was: {out:?}"
    );
    assert!(!out.iter().any(is_hint));
}

// ── recognition ─────────────────────────────────────────────────────────────

/// The control. Every refusal below is one edit away from this, so a pass that
/// recognised nothing would fail here first.
#[test]
fn test_gather_prefetch_hints_the_counting_gather() {
    let out = rewritten(vec![loop_over(gather(HirType::I64, HirType::I64))]);
    assert_eq!(out.len(), 2, "the hint is prepended: {out:?}");
    assert!(is_hint(&out[0]), "the hint comes first: {out:?}");
}

/// The hint addresses the **table**, not the index array — the whole point is
/// the load the hardware cannot predict.
#[test]
fn test_gather_prefetch_addresses_the_table() {
    let out = rewritten(vec![loop_over(gather(HirType::I64, HirType::I64))]);
    let HirStmtKind::Expression(e) = &out[0].kind else {
        panic!("the hint is an expression statement")
    };
    let HirExprKind::Prefetch(place) = &e.kind else {
        panic!("the hint is a prefetch")
    };
    let HirExprKind::Index(ix) = &place.kind else {
        panic!("the place is an indexed access")
    };
    assert!(
        matches!(ix.receiver.kind, HirExprKind::Local(id) if id == LocalId::new(TABLE)),
        "the prefetched place must be the table: {:?}",
        ix.receiver.kind
    );
}

/// The lookahead is clamped, and the clamp is what makes the inner read safe
/// without a guard. Both halves are asserted, because either alone would pass
/// on a build that dropped the other.
#[test]
fn test_gather_prefetch_clamps_the_lookahead() {
    let out = rewritten(vec![loop_over(gather(HirType::I64, HirType::I64))]);
    let HirStmtKind::Expression(e) = &out[0].kind else {
        panic!("expression")
    };
    let HirExprKind::Prefetch(place) = &e.kind else {
        panic!("prefetch")
    };
    let HirExprKind::Index(outer) = &place.kind else {
        panic!("index")
    };
    let HirExprKind::Index(inner) = &outer.idx.kind else {
        panic!("the outer index is the index-array read")
    };
    assert!(
        matches!(inner.idx.kind, HirExprKind::Ternary(_)),
        "the lookahead must be clamped: {:?}",
        inner.idx.kind
    );
    assert_eq!(
        inner.check,
        BoundsCheckPolicy::Elided,
        "the clamp is the proof, so the read carries no guard"
    );
}

/// The clamp's comparison is **unsigned**: that is what rejects a negative
/// `j + D` with the same instruction that rejects an overlarge one. A signed
/// compare would admit a negative index into an elided read.
#[test]
fn test_gather_prefetch_clamps_with_an_unsigned_compare() {
    let out = rewritten(vec![loop_over(gather(HirType::I64, HirType::I64))]);
    let HirStmtKind::Expression(e) = &out[0].kind else {
        panic!("expression")
    };
    let HirExprKind::Prefetch(place) = &e.kind else {
        panic!("prefetch")
    };
    let HirExprKind::Index(outer) = &place.kind else {
        panic!("index")
    };
    let HirExprKind::Index(inner) = &outer.idx.kind else {
        panic!("inner index")
    };
    let HirExprKind::Ternary(t) = &inner.idx.kind else {
        panic!("ternary")
    };
    let HirExprKind::CmpBinary(c) = &t.cond.kind else {
        panic!("the clamp's condition is a comparison")
    };
    assert_eq!(c.signedness, ScalarSignedness::Unsigned);
}

/// Every emitted node carries a fresh id. The table, the index array and the
/// affine index are each re-emitted, and a duplicate id is what makes a later
/// node-keyed table answer for the wrong node.
#[test]
fn test_gather_prefetch_emits_distinct_node_ids() {
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};
    struct Ids(Vec<u32>);
    impl HirVisit for Ids {
        fn visit_expr(&mut self, e: &HirExpr) {
            self.0.push(e.id.0);
            axle_hir::visitor::walk_hir_expr(self, e);
        }
    }
    let out = rewritten(vec![loop_over(gather(HirType::I64, HirType::I64))]);
    let mut ids = Ids(Vec::new());
    walk_hir_stmt(&mut ids, &out[0]);
    let mut seen = ids.0.clone();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), ids.0.len(), "an id is reused: {:?}", ids.0);
}

/// One hint per loop. A second gather over the same table would ask for a line
/// the first already requested.
#[test]
fn test_gather_prefetch_hints_once_per_loop() {
    let mut stmt = loop_over(gather(HirType::I64, HirType::I64));
    if let HirStmtKind::ForOf(fo) = &mut stmt.kind {
        let second = gather(HirType::I64, HirType::I64);
        fo.body
            .stmts
            .push(HirStmt::new(HirStmtKind::Expression(second), sp()));
    }
    let out = rewritten(vec![stmt]);
    assert_eq!(
        out.iter().filter(|s| is_hint(s)).count(),
        1,
        "exactly one hint: {out:?}"
    );
}

// ── refusal ─────────────────────────────────────────────────────────────────

/// An affine read walks in step, and the hardware prefetcher already has it.
#[test]
fn test_gather_prefetch_refuses_an_affine_read() {
    refused(index(
        local(TABLE, arr(HirType::I64)),
        local(IND, HirType::I64),
        HirType::I64,
    ));
}

/// **The refusal that is not about the outer index.** `table[v]` for a plain
/// non-induction local is scattered exactly as a gather is — and there is no
/// `v` at `j + D` to read, so nothing can be anticipated.
#[test]
fn test_gather_prefetch_refuses_a_scatter_with_no_lookahead() {
    refused(index(
        local(TABLE, arr(HirType::I64)),
        local(9, HirType::I64),
        HirType::I64,
    ));
}

/// The index array must be walked affinely: a gather *through* a gather has no
/// index at `j + D` either.
#[test]
fn test_gather_prefetch_refuses_a_doubly_scattered_index() {
    let inner_inner = index(
        local(INDEX, arr(HirType::I64)),
        local(9, HirType::I64),
        HirType::I64,
    );
    let inner = index(local(INDEX, arr(HirType::I64)), inner_inner, HirType::I64);
    refused(index(local(TABLE, arr(HirType::I64)), inner, HirType::I64));
}

/// The table is emitted a second time, so it must be a bare local: an
/// expression would be re-evaluated and may not answer twice.
#[test]
fn test_gather_prefetch_refuses_a_computed_table() {
    let computed = index(
        local(5, arr(arr(HirType::I64))),
        local(IND, HirType::I64),
        arr(HirType::I64),
    );
    let inner = index(
        local(INDEX, arr(HirType::I64)),
        local(IND, HirType::I64),
        HirType::I64,
    );
    refused(index(computed, inner, HirType::I64));
}

/// An owning element type carries teardown decisions this pass has no reason to
/// open.
#[test]
fn test_gather_prefetch_refuses_a_non_scalar_table() {
    refused(gather(HirType::String, HirType::I64));
}

/// The index array holds indices, so its elements are integers.
#[test]
fn test_gather_prefetch_refuses_a_non_integer_index_array() {
    refused(gather(HirType::I64, HirType::F64));
}

/// Outside a loop there is no next iteration to anticipate.
#[test]
fn test_gather_prefetch_leaves_a_bare_gather_alone() {
    let mut program = HirProgram::default();
    program.functions.push(HirFunction {
        id: axle_hir::FunctionId::new(0),
        name: "main".into(),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(gather(HirType::I64, HirType::I64)),
                sp(),
            )],
            sp(),
        ),
        ..Default::default()
    });
    run(&mut program);
    assert_eq!(program.functions[0].body.stmts.len(), 1);
}

/// A destructuring `for` names no single induction variable, so the premise
/// every classification rests on is absent.
#[test]
fn test_gather_prefetch_refuses_a_destructuring_loop() {
    let mut stmt = loop_over(gather(HirType::I64, HirType::I64));
    if let HirStmtKind::ForOf(fo) = &mut stmt.kind {
        fo.pattern = HirForPattern::Destructure(vec![LocalId::new(IND), LocalId::new(7)]);
    }
    let out = rewritten(vec![stmt]);
    assert_eq!(out.len(), 1, "no induction, no hint: {out:?}");
}

/// An empty program is answered without a panic.
#[test]
fn test_gather_prefetch_handles_an_empty_program() {
    let mut program = HirProgram::default();
    run(&mut program);
    assert!(program.functions.is_empty());
}
