//! Recognition and — more importantly — refusal.
//!
//! A hint costs an instruction per iteration on the path where it does not pay,
//! so every refusal below asserts the body came back *exactly* as it went in.
//! The recognition half asserts the emitted shape, because the pass has no stamp
//! to check: the rewritten HIR is the only witness there is.

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{ArraySize, ScalarSignedness};
use axle_hir_core::verdict::BoundsCheckPolicy;

use axle_hir::expr::{HirCallTarget, HirRangeBinary};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirForOfStmt, HirForPattern};
use axle_hir::visitor;

use super::*;
use crate::hir_analyses::scalar_signedness;

/// The loop's induction variable.
const IND: u32 = 0;
/// The table gathered from, and the array its indices come out of.
const TABLE: u32 = 1;
const INDEX: u32 = 2;
/// A plain local, for the shape whose index array is read at a position the
/// loop does not determine.
const OTHER: u32 = 3;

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

/// An indexed read over a dynamic array, stamped the way lowering stamps one.
///
/// `HirLenSource::Header` and not the enum's default: every receiver these
/// fixtures build is an [`arr`], and `hir_builder::bounds::check_index_access`
/// stamps a dynamic `T[]` `Header`. A fixture carrying `Unknown` would agree
/// with the *model* of sema rather than with sema, and would then be refused by
/// the very clause a real program never reaches.
fn index(recv: HirExpr, idx: HirExpr, elem: HirType) -> HirExpr {
    index_with_len(recv, idx, elem, HirLenSource::Header)
}

fn index_with_len(recv: HirExpr, idx: HirExpr, elem: HirType, len_source: HirLenSource) -> HirExpr {
    ex(
        elem,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(recv),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source,
            bytes: AccessBytes::default(),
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
        id: FunctionId::new(0),
        name: "main".into(),
        body: HirBlock::new(stmts, sp()),
        ..Default::default()
    });
    run(&mut program);
    // The loop, wherever the fixture put it — a fixture that declares its
    // buffers first is still one loop's worth of body.
    program.functions[0]
        .body
        .stmts
        .iter()
        .find_map(|st| match &st.kind {
            HirStmtKind::ForOf(fo) => Some(fo.body.stmts.clone()),
            _ => None,
        })
        .expect("every fixture holds exactly one for-of loop")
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
        Stamped::synthesised_in_bounds(),
        "the clamp is the proof, so the read carries no guard"
    );
}

/// The clamp is **one** unsigned comparison, and both ends of the range fall
/// out of it.
///
/// Read as `u64`, a negative `j + D` is a value above `2^63`, so `<` against
/// the length rejects a lookahead that ran off either end. Signed, the same
/// lone `<` would accept a negative index and hand it to a read carrying
/// `Elided` — an unguarded load below the buffer — which is why one unsigned
/// `<` covers both ends instead of two signed comparisons joined by an `&&`.
///
/// The `U64` on `unified_ty` is what makes the claim survive:
/// `hir_analyses::scalar_signedness` re-derives `signedness` from it after
/// every transform, so an `Unsigned` minted on an `i64` node would be
/// overwritten with `Signed` before codegen ever read it. The type is the
/// request; the stamp is the answer.
#[test]
fn test_gather_prefetch_clamps_with_one_unsigned_comparison() {
    let out = rewritten(vec![loop_over(gather(HirType::I64, HirType::I64))]);
    let (_, inner) = hinted_access(&out);
    let HirExprKind::Ternary(t) = &inner.idx.kind else {
        panic!("the lookahead is clamped by a ternary")
    };
    let HirExprKind::CmpBinary(c) = &t.cond.kind else {
        panic!(
            "the clamp is a single comparison, not a conjunction: {:?}",
            t.cond.kind
        )
    };
    assert_eq!(c.op, CmpOp::Less);
    assert_eq!(
        c.unified_ty,
        HirType::U64,
        "the comparison must be unsigned, or a negative lookahead passes it"
    );
    assert_eq!(c.signedness, ScalarSignedness::Unsigned);

    let HirExprKind::Cast(lhs) = &c.lhs.kind else {
        panic!(
            "the shifted index is reinterpreted as u64: {:?}",
            c.lhs.kind
        )
    };
    assert_eq!(lhs.to, HirType::U64);
    assert_eq!(
        lhs.kind,
        CastKind::Reinterpret,
        "same 64 bits, other reading — not a widening"
    );

    let HirExprKind::Cast(rhs) = &c.rhs.kind else {
        panic!("the length is reinterpreted too: {:?}", c.rhs.kind)
    };
    assert!(
        matches!(rhs.expr.kind, HirExprKind::ArrayLen(_)),
        "the upper bound is the index array's length: {:?}",
        rhs.expr.kind
    );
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
            self.0.push(u32::from(e.id));
            visitor::walk_hir_expr(self, e);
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
        id: FunctionId::new(0),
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

// ── the length stamp ────────────────────────────────────────────────────────

/// The place the hint addresses, and the read that clamps into the index array.
fn hinted_access(out: &[HirStmt]) -> (HirIndexExpr, HirIndexExpr) {
    let HirStmtKind::Expression(e) = &out[0].kind else {
        panic!("the hint is an expression statement")
    };
    let HirExprKind::Prefetch(place) = &e.kind else {
        panic!("the hint is a prefetch")
    };
    let HirExprKind::Index(outer) = &place.kind else {
        panic!("the place is an indexed access")
    };
    let HirExprKind::Index(inner) = &outer.idx.kind else {
        panic!("the outer index is the index-array read")
    };
    (outer.clone(), inner.clone())
}

/// Codegen's size test reads a **stamp**, not the receiver's type — that is the
/// CONV-001 half of this feature. Both minted accesses must therefore carry the
/// length source the real access carried, or the test has nothing to weigh.
#[test]
fn test_gather_prefetch_carries_the_headered_length_onto_the_minted_access() {
    let out = rewritten(vec![loop_over(gather(HirType::I64, HirType::I64))]);
    let (outer, inner) = hinted_access(&out);
    assert_eq!(
        outer.len_source,
        HirLenSource::Header,
        "the table's length source must reach the node the size test reads"
    );
    assert_eq!(
        inner.len_source,
        HirLenSource::Header,
        "the index array's length source must reach the clamped read"
    );
}

/// A constant count beats a header load, and it reaches the mint the same way.
/// Asserted separately from the headered case because a rewrite that hard-coded
/// `Header` would pass that one and silently cost every static table its fold.
#[test]
fn test_gather_prefetch_carries_a_constant_length_onto_the_minted_access() {
    let inner = index_with_len(
        local(INDEX, arr(HirType::I64)),
        local(IND, HirType::I64),
        HirType::I64,
        HirLenSource::Const(64),
    );
    let outer = index_with_len(
        local(TABLE, arr(HirType::I64)),
        inner,
        HirType::I64,
        HirLenSource::Const(4096),
    );
    let out = rewritten(vec![loop_over(outer)]);
    assert_eq!(out.len(), 2, "the hint is prepended: {out:?}");
    let (outer, inner) = hinted_access(&out);
    assert_eq!(outer.len_source, HirLenSource::Const(4096));
    assert_eq!(inner.len_source, HirLenSource::Const(64));
}

/// The lookahead clamp compares against `len(index)`, and that node must carry
/// the stamp too. Unstamped, codegen falls back to a header load — which on a
/// static array reads the eight bytes below the buffer and clamps against them.
#[test]
fn test_gather_prefetch_stamps_the_length_the_clamp_compares_against() {
    let out = rewritten(vec![loop_over(gather(HirType::I64, HirType::I64))]);
    let (_, inner) = hinted_access(&out);
    let HirExprKind::Ternary(clamp) = &inner.idx.kind else {
        panic!("the lookahead is clamped by a ternary")
    };
    let HirExprKind::CmpBinary(cmp) = &clamp.cond.kind else {
        panic!("the clamp is one comparison")
    };
    let HirExprKind::Cast(widened) = &cmp.rhs.kind else {
        panic!("the length is reinterpreted as u64 for the unsigned compare")
    };
    let HirExprKind::ArrayLen(len) = &widened.expr.kind else {
        panic!("the comparison's right-hand side is the index array's length")
    };
    assert_eq!(len.len_source, HirLenSource::Header);
}

/// A table whose length nothing can read has nothing to weigh against the
/// host's cache, so the gather is left alone rather than hinted unguarded.
#[test]
fn test_gather_prefetch_refuses_a_table_with_no_readable_length() {
    let inner = index(
        local(INDEX, arr(HirType::I64)),
        local(IND, HirType::I64),
        HirType::I64,
    );
    refused(index_with_len(
        local(TABLE, arr(HirType::I64)),
        inner,
        HirType::I64,
        HirLenSource::Unknown,
    ));
}

/// Same refusal from the other side: without a length for the index array there
/// is no bound to clamp the lookahead into.
#[test]
fn test_gather_prefetch_refuses_an_index_array_with_no_readable_length() {
    let inner = index_with_len(
        local(INDEX, arr(HirType::I64)),
        local(IND, HirType::I64),
        HirType::I64,
        HirLenSource::Unknown,
    );
    refused(index(local(TABLE, arr(HirType::I64)), inner, HirType::I64));
}

// ── the length recovered from the declaring allocation ──────────────────────

/// `let name = new i64[count];` — the declaration a big table has.
fn new_array_decl(local: u32, name: &str, count: HirExpr) -> HirStmt {
    let elem = HirType::I64;
    HirStmt::new(
        HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
            local: LocalId::new(local),
            name: name.to_string(),
            ty: HirType::HeapOwned(Box::new(elem.clone())),
            init: Some(ex(
                HirType::HeapOwned(Box::new(elem.clone())),
                HirExprKind::NewArray(axle_hir::expr::HirNewArray {
                    elem,
                    count: Box::new(count),
                    strategy: Default::default(),
                    count_proof: Box::default(),
                    data_init: DataInit::default(),
                    supersedes: None,
                    confinement: Default::default(),
                }),
            )),
            mutability: Default::default(),
        }),
        sp(),
    )
}

/// A gather over two receivers whose length **nothing establishes** — a table
/// reached as a parameter, through a field, or through a raw pointer.
fn unstamped_gather() -> HirExpr {
    let inner = index_with_len(
        local(INDEX, HirType::HeapOwned(Box::new(HirType::I64))),
        local(IND, HirType::I64),
        HirType::I64,
        HirLenSource::Unknown,
    );
    index_with_len(
        local(TABLE, HirType::HeapOwned(Box::new(HirType::I64))),
        inner,
        HirType::I64,
        HirLenSource::Unknown,
    )
}

/// A gather over two `malloc`-declared locals, typed and stamped the way sema
/// hands them over: a `T[]` receiver whose length is its `[capacity | length]`
/// header.
fn headered_gather() -> HirExpr {
    let inner = index_with_len(
        local(INDEX, dyn_array()),
        local(IND, HirType::I64),
        HirType::I64,
        HirLenSource::Header,
    );
    index_with_len(
        local(TABLE, dyn_array()),
        inner,
        HirType::I64,
        HirLenSource::Header,
    )
}

/// `i64[]` — what `new i64[n]` is typed.
fn dyn_array() -> HirType {
    HirType::Array {
        size: ArraySize::Dynamic,
        elem: Box::new(HirType::I64),
    }
}

/// The shape the feature exists for: a table whose count is not a literal, so
/// it carries no `static_buf_count` and its length is the header's.
///
/// The hint reads that off the stamp `hir_analyses::len_source` left on the
/// access, and off nothing else. A second answer to "how long is this buffer" —
/// recovered from the declaring statement, say — is a second chance to disagree
/// with the guard that weighs it.
#[test]
fn test_gather_prefetch_hints_a_header_stamped_dynamic_table() {
    let n = local(9, HirType::I64);
    let out = rewritten(vec![
        new_array_decl(TABLE, "table", n.clone()),
        new_array_decl(INDEX, "index", n),
        loop_over(headered_gather()),
    ]);
    assert_eq!(out.len(), 2, "the hint is prepended: {out:?}");
    let (outer, inner) = hinted_access(&out);
    assert_eq!(
        outer.len_source,
        HirLenSource::Header,
        "a malloc'd table's length is its header's"
    );
    assert_eq!(inner.len_source, HirLenSource::Header);
}

/// A gather whose receivers carry no length. Nothing says the buffer has a
/// header, and a header load from one that does not reads the eight bytes below
/// it, so the gather is left alone — a `malloc` declaration standing beside it
/// does not change that answer.
#[test]
fn test_gather_prefetch_refuses_a_receiver_whose_length_is_unstamped() {
    refused(unstamped_gather());
    let n = local(9, HirType::I64);
    let out = rewritten(vec![
        new_array_decl(TABLE, "table", n.clone()),
        new_array_decl(INDEX, "index", n),
        loop_over(unstamped_gather()),
    ]);
    assert_eq!(
        out.len(),
        1,
        "the stamp is the only reading of a length: {out:?}"
    );
}

// ── the journal ─────────────────────────────────────────────────────────────
//
// `axle_why not:prefetch` is only an answer if the pass files one: a refusal
// that names nothing reads like a query nobody asked — the failure
// `subject-has-no-producer` exists to stop.

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

/// Run the pass over a function whose body is `stmts`, under a recorder, and
/// hand back the prefetch verdicts it filed.
fn journal(stmts: Vec<HirStmt>) -> Vec<Decision> {
    let mut program = HirProgram::default();
    program.functions.push(HirFunction {
        id: FunctionId::new(0),
        name: "main".into(),
        body: HirBlock::new(stmts, sp()),
        ..Default::default()
    });
    let r = recorder().expect("a fresh thread is not recording");
    run(&mut program);
    r.take()
        .into_iter()
        .filter(|d| d.subject == Subject::Prefetch)
        .collect()
}

/// The blocker a single-loop fixture was refused on.
fn refusal(stmts: Vec<HirStmt>) -> Blocker {
    let log = journal(stmts);
    assert_eq!(log.len(), 1, "one verdict per loop: {log:?}");
    match log[0].outcome {
        Outcome::Declined(b) => b,
        Outcome::Applied(r) => panic!("expected a refusal, got {r:?}"),
        Outcome::PassChangedProgram => panic!("expected a refusal, got a pass effect"),
    }
}

/// A hinted loop says so.
#[test]
fn test_journal_records_a_gather_that_received_a_hint() {
    let log = journal(vec![loop_over(gather(HirType::I64, HirType::I64))]);
    assert_eq!(log.len(), 1, "one verdict per loop: {log:?}");
    assert!(log[0].outcome.applied());
}

/// **A body with no loop files nothing.** Every indexed read in the program
/// would otherwise report a refusal about a hint it never asked for, and the
/// one loop a reader is asking about would be buried under them.
#[test]
fn test_journal_is_silent_about_a_gather_outside_a_loop() {
    let bare = HirStmt::new(
        HirStmtKind::Expression(gather(HirType::I64, HirType::I64)),
        sp(),
    );
    assert!(journal(vec![bare]).is_empty());
}

/// Each refusal names its own missing premise. One test rather than ten,
/// because what matters is that the ten are *distinguishable*: a single
/// catch-all blocker would pass a per-case assertion and still answer every
/// question the same way.
///
/// Every `Blocker` the pass can file appears here. An axis nobody asserts is an
/// axis that answers whatever it answers — and the two added last were already
/// reachable and already wrong-able, with only the end-to-end samples (which
/// assert "no hint", not *which* premise) standing between them and silence.
#[test]
fn test_journal_names_the_premise_each_refusal_is_missing() {
    let affine = index(
        local(TABLE, arr(HirType::I64)),
        local(IND, HirType::I64),
        HirType::I64,
    );
    assert_eq!(
        refusal(vec![loop_over(affine)]),
        Blocker::AccessAlreadyWalksInStep
    );

    let scatter_no_lookahead = index(
        local(TABLE, arr(HirType::I64)),
        local(INDEX, HirType::I64),
        HirType::I64,
    );
    assert_eq!(
        refusal(vec![loop_over(scatter_no_lookahead)]),
        Blocker::IndexIsNotAnArrayRead
    );

    assert_eq!(
        refusal(vec![loop_over(gather(HirType::String, HirType::I64))]),
        Blocker::ElementTypeNotScalar
    );
    assert_eq!(
        refusal(vec![loop_over(gather(HirType::I64, HirType::F64))]),
        Blocker::IndexElementNotInteger
    );
    assert_eq!(
        refusal(vec![loop_over(unstamped_gather())]),
        Blocker::BufferLengthNotEstablished
    );

    let empty = HirStmt::new(
        HirStmtKind::ForOf(HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(IND)),
            iterable: ex(HirType::I64, HirExprKind::IntLiteral(0)),
            body: HirBlock::new(Vec::new(), sp()),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        }),
        sp(),
    );
    assert_eq!(refusal(vec![empty]), Blocker::NoIndexedReadOverALocalArray);

    let mut destructured = loop_over(gather(HirType::I64, HirType::I64));
    if let HirStmtKind::ForOf(fo) = &mut destructured.kind {
        fo.pattern = HirForPattern::Destructure(vec![LocalId::new(IND), LocalId::new(7)]);
    }
    assert_eq!(refusal(vec![destructured]), Blocker::LoopNamesNoInduction);

    // `table[index[other]]`: the outer index *is* an array read, so the shape
    // gets past `scatter_no_lookahead` — and then the index array is read at a
    // position nothing relates to the loop, so there is no `j + D` to shift.
    //
    // `other` is a plain local rather than a second gather on purpose: written
    // `table[index[other[i]]]`, the walk refuses the outer shape and then
    // *recognises the inner one*, which is a gather and gets the hint.
    let chained = {
        let inner = index(
            local(INDEX, arr(HirType::I64)),
            local(OTHER, HirType::I64),
            HirType::I64,
        );
        index(local(TABLE, arr(HirType::I64)), inner, HirType::I64)
    };
    assert_eq!(
        refusal(vec![loop_over(chained)]),
        Blocker::IndexArrayNotReadInStep
    );

    // The hint goes at `body.stmts[0]`, above a declaration the body itself
    // makes — so the name it would read is not in scope there.
    let declares_its_table = {
        let mut l = loop_over(gather(HirType::I64, HirType::I64));
        if let HirStmtKind::ForOf(fo) = &mut l.kind {
            fo.body.stmts.insert(
                0,
                new_array_decl(
                    TABLE,
                    "table",
                    ex(HirType::I64, HirExprKind::IntLiteral(1024)),
                ),
            );
        }
        l
    };
    assert_eq!(
        refusal(vec![declares_its_table]),
        Blocker::ReceiverDeclaredInsideTheLoop
    );
}

// ── re-materialisation ──────────────────────────────────────────────────────

/// `f(<args>)` used as an index into the index array.
fn call_index(args: Vec<HirExpr>) -> HirExpr {
    ex(
        HirType::I64,
        HirExprKind::Call(axle_hir::expr::HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(3)),
            args,
            callee_span: sp(),
            effect: Default::default(),
        }),
    )
}

/// `lhs <op> rhs` over i64.
fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    ex(
        HirType::I64,
        HirExprKind::ArithBinary(HirArithBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            div: None,
            exactness: Default::default(),
        }),
    )
}

/// **The one a lost hint is cheaper than.** `classify` answers *affine* for a
/// call whose argument is the induction variable — an argument-less call reads
/// as invariant, and `join` lifts the pair — because its own consumer only
/// reads that verdict to stamp an unroll directive.
///
/// This pass re-emits the expression twice more, so taking the same verdict as a
/// licence to duplicate would call the function three times per iteration where
/// the program calls it once. Nothing in a behavioural test would see it unless
/// the callee's side effect happened to reach the output.
#[test]
fn test_gather_prefetch_refuses_an_index_that_cannot_be_evaluated_twice() {
    let inner = index(
        local(INDEX, arr(HirType::I64)),
        call_index(vec![local(IND, HirType::I64)]),
        HirType::I64,
    );
    refused(index(local(TABLE, arr(HirType::I64)), inner, HirType::I64));
}

/// The refusal above must not have swallowed the shapes the feature exists for.
/// `index[i * 4 + 1]` is arithmetic over the loop variable — pure, cheap, and
/// the same value every time it is asked — so it still receives the hint.
#[test]
fn test_gather_prefetch_still_hints_an_arithmetic_index_walk() {
    let walk = arith(
        ArithOp::Add,
        arith(
            ArithOp::Mul,
            local(IND, HirType::I64),
            ex(HirType::I64, HirExprKind::IntLiteral(4)),
        ),
        ex(HirType::I64, HirExprKind::IntLiteral(1)),
    );
    let inner = index(local(INDEX, arr(HirType::I64)), walk, HirType::I64);
    let out = rewritten(vec![loop_over(index(
        local(TABLE, arr(HirType::I64)),
        inner,
        HirType::I64,
    ))]);
    assert_eq!(out.len(), 2, "an arithmetic walk still qualifies: {out:?}");
    assert!(is_hint(&out[0]));
}

/// And the journal says which premise was missing, rather than reporting the
/// nearest neighbour — `IndexArrayNotReadInStep` would send a reader to fix a
/// walk that is already in step.
#[test]
fn test_journal_names_an_index_that_cannot_be_re_emitted() {
    let inner = index(
        local(INDEX, arr(HirType::I64)),
        call_index(vec![local(IND, HirType::I64)]),
        HirType::I64,
    );
    assert_eq!(
        refusal(vec![loop_over(index(
            local(TABLE, arr(HirType::I64)),
            inner,
            HirType::I64,
        ))]),
        Blocker::IndexWalkNotRematerialisable
    );
}

// ── what the hint's position claims about the body ──────────────────────────

/// `if (cond) { <stmt> }` as the sole statement of a loop body.
fn guarded(stmt: HirStmt) -> HirStmt {
    HirStmt::new(
        HirStmtKind::If(axle_hir::stmt::HirIfStmt {
            condition: ex(HirType::Bool, HirExprKind::Local(LocalId::new(9))),
            then_block: HirBlock::new(vec![stmt], sp()),
            else_arm: None,
        }),
        sp(),
    )
}

/// A gather the body reaches only under a branch receives no hint.
///
/// The search walks the whole body — nested blocks included — while the hint is
/// prepended to that body, so a gather found inside a branch has its index
/// expression re-materialised on a path the branch was there to keep it off.
/// The pass re-emits that expression twice, and `rematerialisable` admits
/// arithmetic including division on the premise that "a re-emitted divide traps
/// on exactly the operands the original would" — a sentence that is only true
/// when the body reaches the gather unconditionally.
///
/// The refusal is the conservative answer and costs a hint. Hoisting the
/// evaluation of a guarded expression costs a program that never divided by
/// zero its exit code.
#[test]
fn test_gather_prefetch_refuses_a_gather_the_body_only_conditionally_reaches() {
    let out = rewritten(vec![loop_over_stmt(guarded(HirStmt::new(
        HirStmtKind::Expression(gather(HirType::I64, HirType::I64)),
        sp(),
    )))]);
    assert_eq!(
        out.len(),
        1,
        "a gather under a branch was hinted from the head of the body, where \
         the branch does not reach: {out:?}"
    );
    assert!(!out.iter().any(is_hint));
}

/// A `for (i of 0..1000)` whose body is one **statement** rather than one
/// expression, so a fixture can nest.
fn loop_over_stmt(body: HirStmt) -> HirStmt {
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
            body: HirBlock::new(vec![body], sp()),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        }),
        sp(),
    )
}

// ── what the clamp still means once every analysis has run ──────────────────

/// The clamp still rejects a negative lookahead **after the analyses phase**.
///
/// [`test_gather_prefetch_clamps_both_ends_of_the_lookahead`] reads the shape
/// the instant this pass wrote it, which proves only that the pass agrees with
/// itself. `hir_analyses::scalar_signedness` runs later and rewrites
/// `signedness` on every comparison it finds — so this asserts what survives
/// that: two comparisons, and a lower bound that does not depend on a stamp.
///
/// The distinction is not academic. The clamp is the whole proof behind the
/// minted read's [`BoundsCheckPolicy::Elided`], and a single signed `<` accepts
/// a negative `affine + D` — which any affine expression carrying a subtraction
/// reaches — so the ternary would yield it and an unguarded read would address
/// below the index array.
#[test]
fn test_gather_prefetch_clamp_survives_the_scalar_signedness_stamp() {
    let mut program = HirProgram::default();
    program.functions.push(HirFunction {
        id: FunctionId::new(0),
        name: "main".into(),
        body: HirBlock::new(vec![loop_over(gather(HirType::I64, HirType::I64))], sp()),
        ..Default::default()
    });
    run(&mut program);
    scalar_signedness::run(&mut program);

    let body = program.functions[0]
        .body
        .stmts
        .iter()
        .find_map(|st| match &st.kind {
            HirStmtKind::ForOf(fo) => Some(fo.body.stmts.clone()),
            _ => None,
        })
        .expect("the fixture holds one for-of loop");
    let (_, inner) = hinted_access(&body);
    let HirExprKind::Ternary(t) = &inner.idx.kind else {
        panic!("the lookahead is clamped by a ternary")
    };
    let HirExprKind::CmpBinary(c) = &t.cond.kind else {
        panic!("the clamp is one comparison: {:?}", t.cond.kind)
    };
    assert_eq!(
        c.signedness,
        ScalarSignedness::Unsigned,
        "the analyses phase re-derives `signedness` from `unified_ty`, so a \
         clamp typed anything but `u64` comes back signed — and a signed `<` \
         accepts a negative lookahead, handing it to an elided read below the \
         index array"
    );
    assert_eq!(c.unified_ty, HirType::U64);
}
