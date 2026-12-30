//! Unit tests of the LICM pass: what the rewrite lifts out of each loop
//! form, and what it leaves in place.

use std::collections::{HashMap, HashSet};

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::ops::ArithOp;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
use axle_hir_core::verdict::{
    AccessBytes, ArithOverflow, BoundsCheckPolicy, HirLenSource, IndexSignedness, LoadAbiAttrs,
    MemoryEffect, OverflowSafety, PlainOverflow, PurityInfo,
};

use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr,
    HirIndexExpr, HirLValue,
};
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::{
    HirArrayCopyStmt, HirBlock, HirDoWhileStmt, HirForLoopStmt, HirForPattern, HirIfStmt, HirStmt,
    HirStmtKind, HirVariableDecl, HirWhileStmt,
};
use axle_hir::visitor::HirStmtRewrite;

use axle_sema_facts::place::addr_taken::AddressTaken;

use crate::hir_passes::LocalMinter;

use super::first_iteration::{FirstIterationPrefix, LoopEntry};
use super::invariance::{hoistable_init_under, HoistFacts};
use super::rewrite::Licm;

fn local(id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::I32,
        HirExprKind::Local(LocalId::new(id)),
    )
}

fn product(a: HirExpr, b: HirExpr, safety: OverflowSafety) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Mul,
            lhs: Box::new(a),
            rhs: Box::new(b),
            unified_ty: HirType::I32,
            exactness: safety,
        }),
    )
}

/// A product that cannot trap: the tests that use it are about where a
/// computation may move, not about what its overflow means.
fn mul(a: HirExpr, b: HirExpr) -> HirExpr {
    product(a, b, OverflowSafety::of(ArithOverflow::Wrapping))
}

/// The plain `*` operator no analysis bounded: it aborts on overflow.
fn exact_mul(a: HirExpr, b: HirExpr) -> HirExpr {
    product(a, b, OverflowSafety::default())
}

fn let_stmt(id: u32, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(id),
            name: format!("v{id}"),
            ty: HirType::I32,
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        Span::new(0, 1),
    )
}

fn assign_stmt(id: u32, value: HirExpr) -> HirStmt {
    let e = HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(id)),
            value: Box::new(value),
        }),
    );
    HirStmt::new(HirStmtKind::Expression(e), Span::new(0, 1))
}

fn while_loop(body: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: local(99),
            body: HirBlock::new(body, Span::new(0, 1)),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::new(0, 1),
    )
}

fn for_of_loop(pattern: HirForPattern, body: Vec<HirStmt>) -> HirStmt {
    for_of_range(int_lit(0), local(50), pattern, body)
}

/// A `for-of` over the half-open range `lo..hi`.
fn for_of_range(lo: HirExpr, hi: HirExpr, pattern: HirForPattern, body: Vec<HirStmt>) -> HirStmt {
    use axle_hir_core::verdict::RangeSignedness;

    use axle_hir::expr::HirRangeBinary;
    use axle_hir::stmt::HirForOfStmt;
    let range = HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::I32,
        HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(lo),
            hi: Box::new(hi),
            signedness: RangeSignedness::default(),
        }),
    );
    HirStmt::new(
        HirStmtKind::ForOf(HirForOfStmt {
            pattern,
            iterable: range,
            body: HirBlock::new(body, Span::new(0, 1)),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        }),
        Span::new(0, 1),
    )
}

/// A `let v<id> : ty = init;` with a caller-chosen type — lets a test
/// declare a non-scalar local whose init is otherwise hoistable.
fn let_stmt_typed(id: u32, ty: HirType, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(id),
            name: format!("v{id}"),
            ty,
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        Span::new(0, 1),
    )
}

fn run_block(stmts: Vec<HirStmt>) -> Vec<HirStmt> {
    let purity = HashMap::new();
    let may_throw = HashSet::new();
    run_block_with_facts(stmts, &purity, &may_throw)
}

/// [`run_block`] with a caller-supplied purity / may-throw snapshot —
/// the pure, non-throwing call-hoisting tests need a `FunctionId` stamped
/// pure / non-throwing (or deliberately not).
fn run_block_with_facts(
    stmts: Vec<HirStmt>,
    purity: &HashMap<FunctionId, PurityInfo>,
    may_throw: &HashSet<FunctionId>,
) -> Vec<HirStmt> {
    run_block_with_facts_and_addr(stmts, purity, may_throw, Default::default())
}

/// [`run_block_with_facts`] with callees stamped as able to abort.
fn run_block_with_trapping_callees(
    stmts: Vec<HirStmt>,
    purity: &HashMap<FunctionId, PurityInfo>,
    may_trap: &HashSet<FunctionId>,
) -> Vec<HirStmt> {
    let may_throw = HashSet::new();
    run_block_with_every_fact(stmts, purity, &may_throw, may_trap, Default::default())
}

/// [`run_block_with_facts`] with a caller-supplied whole-function
/// address-taken set — the aliasing-floor tests need a binding marked
/// address-taken in an enclosing scope the scanned block never shows.
fn run_block_with_facts_and_addr(
    stmts: Vec<HirStmt>,
    purity: &HashMap<FunctionId, PurityInfo>,
    may_throw: &HashSet<FunctionId>,
    addr_taken: AddressTaken,
) -> Vec<HirStmt> {
    run_block_with_every_fact(stmts, purity, may_throw, &HashSet::new(), addr_taken)
}

/// The rewrite under every fact the pass reads.
fn run_block_with_every_fact(
    stmts: Vec<HirStmt>,
    purity: &HashMap<FunctionId, PurityInfo>,
    may_throw: &HashSet<FunctionId>,
    may_trap: &HashSet<FunctionId>,
    addr_taken: AddressTaken,
) -> Vec<HirStmt> {
    let mut ids = NodeIdAllocator::new(1000);
    let mut licm = Licm {
        facts: HoistFacts {
            purity,
            may_throw,
            may_trap,
        },
        minter: LocalMinter::from_seed(1000),
        ids: &mut ids,
        addr_taken,
    };
    let mut block = HirBlock::new(stmts, Span::new(0, 1));
    licm.rewrite_block(&mut block);
    block.stmts
}

fn do_while_loop(body: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::DoWhile(HirDoWhileStmt {
            body: HirBlock::new(body, Span::new(0, 1)),
            condition: local(99),
            meta: Default::default(),
        }),
        Span::new(0, 1),
    )
}

/// A C-style `for (init; cond; update) { body }`. `init` is a fresh
/// `let` (satisfying the fresh-local guard) or `None` (no counter).
fn for_loop(init: Option<HirStmt>, update: Option<HirExpr>, body: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::ForLoop(HirForLoopStmt {
            init: init.map(Box::new),
            condition: Some(local(99)),
            update,
            body: HirBlock::new(body, Span::new(0, 1)),
            meta: Default::default(),
            bounds_prechecks: Vec::new(),
        }),
        Span::new(0, 1),
    )
}

fn assign_expr(id: u32, value: HirExpr) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(id)),
            value: Box::new(value),
        }),
    )
}

fn deref_store(ptr_local: u32, value: HirExpr) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Deref(Box::new(local(ptr_local))),
            value: Box::new(value),
        }),
    )
}

#[test]
fn test_invariant_let_is_hoisted_before_loop() {
    // while (..) { let x = a(0) * b(1); }  →  let x = a*b; while (..) { }
    let out = run_block(vec![while_loop(vec![let_stmt(5, mul(local(0), local(1)))])]);
    assert_eq!(out.len(), 2, "hoisted let + while, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    assert!(matches!(out[1].kind, HirStmtKind::While(_)));
    // The loop body is now empty.
    let HirStmtKind::While(w) = &out[1].kind else {
        panic!("expected while");
    };
    assert!(w.body.stmts.is_empty());
}

/// `let a = w*h; let b = a*s;` — once `a` is in the pre-header it is
/// defined outside the loop, so `b` becomes invariant too and the
/// whole chain lifts in one top-down sweep.
#[test]
fn test_invariant_chain_is_hoisted_whole() {
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, mul(local(0), local(1))),
        let_stmt(6, mul(local(5), local(2))),
    ])]);
    assert_eq!(out.len(), 3, "two hoisted lets + while, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    assert!(matches!(out[1].kind, HirStmtKind::VariableDecl(_)));
    let HirStmtKind::While(w) = &out[2].kind else {
        panic!("expected while");
    };
    assert!(w.body.stmts.is_empty(), "both lets left the body");
}

/// The chain stops where invariance stops: a link whose own local is
/// reassigned in the body stays, and so does everything built on it.
#[test]
fn test_invariant_chain_stops_at_a_reassigned_link() {
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, mul(local(0), local(1))),
        let_stmt(6, mul(local(5), local(2))),
        assign_stmt(5, local(0)),
    ])]);
    assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
}

// ── an exact product may trap: it moves only to where it ran first ──

/// `while (..) { let x = a * b; }` — the loop may run zero times, so
/// hoisting the exact product would raise an overflow abort for a program
/// that never evaluated it. The check stays with the loop.
#[test]
fn test_unproven_exact_product_stays_in_a_loop_that_may_run_zero_times() {
    let prefix = FirstIterationPrefix::at_entry(LoopEntry::MaybeSkipped);
    assert!(
        !exact_product_may_leave(&prefix),
        "the product stays in a loop that may be skipped"
    );
}

/// Whether an unproven exact product may leave a loop whose body is at `prefix`,
/// under the policy where the plain operator traps — asked of the policy
/// directly because the language's own wraps.
fn exact_product_may_leave(prefix: &FirstIterationPrefix) -> bool {
    hoistable_init_under(
        &exact_mul(local(0), local(1)),
        prefix.overflow_traps(),
        PlainOverflow::Traps,
    )
}

/// The `LoopEntry` of the `for-of` statement `for_of`.
fn entry_of(for_of: &HirStmt) -> LoopEntry {
    let HirStmtKind::ForOf(fo) = &for_of.kind else {
        panic!("expected for-of");
    };
    LoopEntry::of_for_of(fo)
}

/// The same product in a `do-while`, whose body runs before any test: the
/// trap fires at the same point of the run, once, so it may leave.
#[test]
fn test_unproven_exact_product_is_hoisted_before_a_do_while() {
    let out = run_block(vec![do_while_loop(vec![let_stmt(
        5,
        exact_mul(local(0), local(1)),
    )])]);
    assert_eq!(out.len(), 2, "hoisted product + do-while, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
}

/// An effect ahead of the product in the body would run after the hoisted
/// trap instead of before it: the product stays.
#[test]
fn test_unproven_exact_product_stays_behind_an_effect_in_a_do_while() {
    let mut prefix = FirstIterationPrefix::at_entry(LoopEntry::AlwaysRuns);
    assert!(
        exact_product_may_leave(&prefix),
        "a do-while runs its first statement first"
    );
    prefix.passed_over(&expr_stmt(call_fn(9, Vec::new())));
    assert!(
        !exact_product_may_leave(&prefix),
        "the call runs before the product"
    );
}

/// A statement left behind that has no effect of its own does not stand in
/// the way: the product still runs first.
#[test]
fn test_unproven_exact_product_hoists_past_an_inert_let_in_a_do_while() {
    let out = run_block(vec![do_while_loop(vec![
        let_stmt(6, add(local(2), local(3))),
        let_stmt(5, exact_mul(local(0), local(1))),
        assign_stmt(2, local(3)),
    ])]);
    assert_eq!(out.len(), 2, "hoisted product + do-while, got {out:#?}");
    let HirStmtKind::DoWhile(dw) = &out[1].kind else {
        panic!("expected do-while");
    };
    assert_eq!(dw.body.stmts.len(), 2, "the variant let and the write stay");
}

#[test]
fn test_unproven_exact_product_is_hoisted_before_a_for_of_over_a_non_empty_range() {
    let out = run_block(vec![for_of_range(
        int_lit(0),
        int_lit(8),
        HirForPattern::Identifier(LocalId::new(7)),
        vec![let_stmt(5, exact_mul(local(0), local(1)))],
    )]);
    assert_eq!(out.len(), 2, "hoisted product + for-of, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
}

#[test]
fn test_unproven_exact_product_stays_in_a_for_of_with_a_runtime_bound() {
    let runtime_bound = for_of_loop(HirForPattern::Identifier(LocalId::new(7)), Vec::new());
    let prefix = FirstIterationPrefix::at_entry(entry_of(&runtime_bound));
    assert!(!exact_product_may_leave(&prefix), "the range may be empty");
}

#[test]
fn test_unproven_exact_product_stays_in_a_for_of_over_an_empty_literal_range() {
    let empty = for_of_range(
        int_lit(5),
        int_lit(5),
        HirForPattern::Identifier(LocalId::new(7)),
        Vec::new(),
    );
    let prefix = FirstIterationPrefix::at_entry(entry_of(&empty));
    assert!(!exact_product_may_leave(&prefix), "the loop never runs");
}

// ── invariant loads ─────────────────────────────────────────────

fn field_of(receiver: HirExpr) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::I32,
        HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(receiver),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }),
    )
}

fn obj_local(id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
        HirExprKind::Local(LocalId::new(id)),
    )
}

/// `while (..) { let s = obj.scale; }` — the body writes no memory, so
/// the load is stable across iterations and lifts out.
#[test]
fn test_invariant_load_is_hoisted_when_the_body_writes_no_memory() {
    let out = run_block(vec![while_loop(vec![let_stmt(5, field_of(obj_local(0)))])]);
    assert_eq!(out.len(), 2, "hoisted let + while, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
}

/// The same load, in a body that stores through a place. `px[i]` may
/// alias `obj`, and Axle has no analysis that says otherwise.
#[test]
fn test_invariant_load_stays_when_the_body_stores_through_a_place() {
    let store = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(local(9)),
                    idx: Box::new(local(8)),
                    idx_signedness: IndexSignedness::default(),
                    check: Stamped::conservative(BoundsCheckPolicy::Checked),
                    len_source: HirLenSource::Unknown,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(local(7)),
            }),
        )),
        Span::new(0, 1),
    );
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, field_of(obj_local(0))),
        store,
    ])]);
    assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
}

/// A call may write through any pointer it was handed.
#[test]
fn test_invariant_load_stays_when_the_body_calls() {
    let call = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::new(0, 1),
                effect: Default::default(),
            }),
        )),
        Span::new(0, 1),
    );
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, field_of(obj_local(0))),
        call,
    ])]);
    assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
}

/// A store `*p = v` as a standalone statement — the memory-write trigger
/// the aliasing-floor tests need in a loop body.
fn deref_store_stmt(ptr_local: u32, value: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(deref_store(ptr_local, value)),
        Span::new(0, 1),
    )
}

/// Aliasing-floor regression: `x` (local 0) is address-taken in an
/// enclosing scope, so the loop body never shows the `&x`, and the body
/// stores through a pointer (`*p = v`). That store may alias `x`, so a
/// pure `let d = x*k` reading `x` must NOT be hoisted — its value is not
/// stable across iterations, and hoisting it lifts a stale product before
/// the loop.
#[test]
fn test_pure_init_reading_address_taken_local_stays_when_body_stores() {
    let mut addr = AddressTaken::default();
    addr.locals.insert(LocalId::new(0));
    let purity = HashMap::new();
    let may_throw = HashSet::new();
    let out = run_block_with_facts_and_addr(
        vec![while_loop(vec![
            deref_store_stmt(8, local(7)),
            let_stmt(5, mul(local(0), local(1))),
        ])],
        &purity,
        &may_throw,
        addr,
    );
    assert_eq!(
        out.len(),
        1,
        "nothing hoisted: x may be aliased by the store"
    );
    let HirStmtKind::While(w) = &out[0].kind else {
        panic!("expected while");
    };
    assert_eq!(w.body.stmts.len(), 2, "the store and the let both stay");
}

/// Control: the same body, but `x` is *not* address-taken. The store then
/// cannot reach `x`, so the pure product is genuinely invariant and lifts
/// out — the aliasing floor bites only when a binding truly escaped.
#[test]
fn test_pure_init_hoists_when_operand_is_not_address_taken() {
    let purity = HashMap::new();
    let may_throw = HashSet::new();
    let out = run_block_with_facts_and_addr(
        vec![while_loop(vec![
            deref_store_stmt(8, local(7)),
            let_stmt(5, mul(local(0), local(1))),
        ])],
        &purity,
        &may_throw,
        Default::default(),
    );
    assert_eq!(
        out.len(),
        2,
        "the invariant product lifts: no aliasing risk"
    );
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
}

/// A bare local read computes nothing; hoisting it only churns the HIR.
#[test]
fn test_bare_leaf_init_is_not_hoisted() {
    let out = run_block(vec![while_loop(vec![let_stmt(5, local(0))])]);
    assert_eq!(out.len(), 1, "a bare `let x = y` stays put");
}

#[test]
fn test_variant_operand_blocks_hoist() {
    // The operand local 0 is reassigned in the body → not invariant.
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, mul(local(0), local(1))),
        assign_stmt(0, local(1)),
    ])]);
    // Nothing hoisted: single while statement, body keeps both stmts.
    assert_eq!(out.len(), 1);
    let HirStmtKind::While(w) = &out[0].kind else {
        panic!("expected while");
    };
    assert_eq!(w.body.stmts.len(), 2);
}

#[test]
fn test_reassigned_candidate_local_not_hoisted() {
    // `let x = a*b; x = a;` — x is reassigned, so its init must stay.
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, mul(local(0), local(1))),
        assign_stmt(5, local(0)),
    ])]);
    assert_eq!(out.len(), 1);
}

#[test]
fn test_forof_invariant_hoisted_induction_blocks_variant() {
    // for i of 0..n {            let base = a*b;   (hoisted)
    //   let base = a*b;     →    for i of 0..n { let step = i*2; }
    //   let step = i*2;          (step reads induction i → stays)
    // }
    let out = run_block(vec![for_of_loop(
        HirForPattern::Identifier(LocalId::new(7)),
        vec![
            let_stmt(5, mul(local(0), local(1))),
            let_stmt(6, mul(local(7), local(2))),
        ],
    )]);
    // `base` lifts out; the for-of keeps only `step`.
    assert_eq!(out.len(), 2, "hoisted base + for-of, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    let HirStmtKind::ForOf(fo) = &out[1].kind else {
        panic!("expected for-of");
    };
    assert_eq!(fo.body.stmts.len(), 1, "step (reads induction) stays");
}

#[test]
fn test_forof_destructure_induction_blocks_hoist() {
    // for (a, b) of .. { let x = a*c; }  — x reads the destructured
    // induction `a`, so it must NOT be hoisted.
    let out = run_block(vec![for_of_loop(
        HirForPattern::Destructure(vec![LocalId::new(0), LocalId::new(1)]),
        vec![let_stmt(5, mul(local(0), local(2)))],
    )]);
    assert_eq!(out.len(), 1, "nothing hoisted: only the for-of");
    let HirStmtKind::ForOf(fo) = &out[0].kind else {
        panic!("expected for-of");
    };
    assert_eq!(fo.body.stmts.len(), 1, "init reading induction stays");
}

#[test]
fn test_non_scalar_let_not_hoisted() {
    // A non-scalar `let p : i32[] = a*b;` (array type) must stay in the
    // body even with an otherwise-invariant init — hoisting it would
    // disturb drop / refcount timing the scalar gate protects against.
    let array_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    };
    let out = run_block(vec![while_loop(vec![let_stmt_typed(
        5,
        array_ty,
        mul(local(0), local(1)),
    )])]);
    assert_eq!(out.len(), 1, "non-scalar let must not hoist");
    let HirStmtKind::While(w) = &out[0].kind else {
        panic!("expected while");
    };
    assert_eq!(w.body.stmts.len(), 1, "non-scalar let stays in body");
}

#[test]
fn test_pure_invariant_hoisted_past_leading_break() {
    // while (..) { if (..) break; let x = a*b; use(x) }
    // `let x = a*b` is only conditionally reached (the break may skip it),
    // but hoisting is legal because `a*b` is pure and non-trapping, so
    // computing it unconditionally is unobservable. The break and the use of
    // x stay in the body.
    let break_in_if = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: local(98),
            then_block: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Break, Span::new(0, 1))],
                Span::new(0, 1),
            ),
            else_arm: None,
        }),
        Span::new(0, 1),
    );
    let use_x = HirStmt::new(HirStmtKind::Expression(local(5)), Span::new(0, 1));
    let out = run_block(vec![while_loop(vec![
        break_in_if,
        let_stmt(5, mul(local(0), local(1))),
        use_x,
    ])]);
    assert_eq!(out.len(), 2, "hoisted let + while, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    let HirStmtKind::While(w) = &out[1].kind else {
        panic!("expected while");
    };
    // The break (inside the if) and the use of x remain in the body.
    assert_eq!(w.body.stmts.len(), 2, "break + use(x) stay in body");
    assert!(matches!(w.body.stmts[0].kind, HirStmtKind::If(_)));
}

// ── do-while ────────────────────────────────────────────────────

/// do { let x = a*b; } while (..)  →  let x = a*b; do { } while (..)
/// The body runs ≥1×, so the hoist is even safer than for `while`.
#[test]
fn test_invariant_let_is_hoisted_before_do_while() {
    let out = run_block(vec![do_while_loop(vec![let_stmt(
        5,
        mul(local(0), local(1)),
    )])]);
    assert_eq!(out.len(), 2, "hoisted let + do-while, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    let HirStmtKind::DoWhile(dw) = &out[1].kind else {
        panic!("expected do-while");
    };
    assert!(dw.body.stmts.is_empty(), "the invariant left the body");
}

/// A variant operand still blocks the hoist under `do-while` — the
/// analysis is the same as `while`, only the arm differs.
#[test]
fn test_do_while_variant_operand_blocks_hoist() {
    let out = run_block(vec![do_while_loop(vec![
        let_stmt(5, mul(local(0), local(1))),
        assign_stmt(0, local(1)),
    ])]);
    assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
}

// ── C-style for ─────────────────────────────────────────────────

/// for (let i = 0; i < n; i = i+1) {          let base = a*b;  (hoisted)
///     let base = a*b;                    →   for (…) { let step = i*2; }
///     let step = i*2;   (reads counter i → stays)
/// }
#[test]
fn test_forloop_invariant_hoisted_with_fresh_init_local() {
    let init = let_stmt(7, mul(local(0), local(0)));
    let update = assign_expr(7, local(0));
    let out = run_block(vec![for_loop(
        Some(init),
        Some(update),
        vec![
            let_stmt(5, mul(local(0), local(1))),
            let_stmt(6, mul(local(7), local(2))),
        ],
    )]);
    assert_eq!(out.len(), 2, "hoisted base + for, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    let HirStmtKind::ForLoop(fl) = &out[1].kind else {
        panic!("expected for");
    };
    assert_eq!(fl.body.stmts.len(), 1, "step (reads counter) stays");
}

/// for (; cond; ) { let base = a*b; } — no fresh-local `init`, so the
/// guard refuses to rewrite and the invariant stays in the body.
#[test]
fn test_forloop_without_fresh_init_local_not_hoisted() {
    let out = run_block(vec![for_loop(
        None,
        None,
        vec![let_stmt(5, mul(local(0), local(1)))],
    )]);
    assert_eq!(out.len(), 1, "nothing hoisted: only the for");
    let HirStmtKind::ForLoop(fl) = &out[0].kind else {
        panic!("expected for");
    };
    assert_eq!(fl.body.stmts.len(), 1, "invariant stays without a counter");
}

/// An `init` that is a bare expression (not a declaration) offers no
/// counter local, so the fresh-local guard still refuses the rewrite.
#[test]
fn test_forloop_non_decl_init_not_hoisted() {
    let init = assign_stmt(3, local(0));
    let out = run_block(vec![for_loop(
        Some(init),
        None,
        vec![let_stmt(5, mul(local(0), local(1)))],
    )]);
    assert_eq!(out.len(), 1, "nothing hoisted: only the for");
    let HirStmtKind::ForLoop(fl) = &out[0].kind else {
        panic!("expected for");
    };
    assert_eq!(fl.body.stmts.len(), 1, "invariant stays: init is no decl");
}

/// for (let i = 0; ..; *p = i) { let s = obj.scale; }
/// The `update` stores through a place, so a hoisted load could go
/// stale — the body writing no memory is not enough. The load stays.
#[test]
fn test_forloop_load_stays_when_update_writes_memory() {
    let init = let_stmt(7, mul(local(0), local(0)));
    let update = deref_store(8, local(7));
    let out = run_block(vec![for_loop(
        Some(init),
        Some(update),
        vec![let_stmt(5, field_of(obj_local(0)))],
    )]);
    assert_eq!(out.len(), 1, "load not hoisted: update writes memory");
    let HirStmtKind::ForLoop(fl) = &out[0].kind else {
        panic!("expected for");
    };
    assert_eq!(fl.body.stmts.len(), 1, "the load stays in the body");
}

/// The counter reassigned by `update` is variant: `let c = i*k` reading
/// it must not hoist even though `k` is external.
#[test]
fn test_forloop_init_reading_counter_stays() {
    let init = let_stmt(7, mul(local(0), local(0)));
    let update = assign_expr(7, local(0));
    let out = run_block(vec![for_loop(
        Some(init),
        Some(update),
        vec![let_stmt(6, mul(local(7), local(2)))],
    )]);
    assert_eq!(out.len(), 1, "nothing hoisted: only the for");
    let HirStmtKind::ForLoop(fl) = &out[0].kind else {
        panic!("expected for");
    };
    assert_eq!(fl.body.stmts.len(), 1, "init reading the counter stays");
}

// ── pure, non-throwing call hoisting ─────────────────────────────

fn call_fn(id: u32, args: Vec<HirExpr>) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::I32,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(id)),
            args,
            callee_span: Span::new(0, 1),
            effect: Default::default(),
        }),
    )
}

fn pure_facts(id: u32) -> (HashMap<FunctionId, PurityInfo>, HashSet<FunctionId>) {
    let mut purity = HashMap::new();
    purity.insert(
        FunctionId::new(id),
        PurityInfo {
            memory_effect: MemoryEffect::None,
            no_free: true,
            no_sync: true,
        },
    );
    (purity, HashSet::new())
}

/// `while (..) { let x = pure(a, b); }` — `pure` is stamped
/// `memory(none)` and absent from `may_throw`; its args are external,
/// the body writes no memory, so the call hoists whole.
#[test]
fn test_invariant_pure_call_is_hoisted_when_body_writes_no_memory() {
    let (purity, may_throw) = pure_facts(9);
    let out = run_block_with_facts(
        vec![while_loop(vec![let_stmt(
            5,
            call_fn(9, vec![local(0), local(1)]),
        )])],
        &purity,
        &may_throw,
    );
    assert_eq!(out.len(), 2, "hoisted call + while, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    let HirStmtKind::While(w) = &out[1].kind else {
        panic!("expected while");
    };
    assert!(w.body.stmts.is_empty(), "the call left the body");
}

/// The same call, but the body also stores through a place — the
/// `body_writes_memory` veto still applies to a pure call, so it stays.
#[test]
fn test_pure_call_stays_when_the_body_stores_through_a_place() {
    let (purity, may_throw) = pure_facts(9);
    let store = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Deref(Box::new(local(3))),
                value: Box::new(local(2)),
            }),
        )),
        Span::new(0, 1),
    );
    let out = run_block_with_facts(
        vec![while_loop(vec![
            let_stmt(5, call_fn(9, vec![local(0), local(1)])),
            store,
        ])],
        &purity,
        &may_throw,
    );
    assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
}

/// A callee missing from `facts.purity` (not proven pure) must not
/// hoist — the conservative default is "keep in place".
#[test]
fn test_call_to_unclassified_function_not_hoisted() {
    let purity = HashMap::new();
    let may_throw = HashSet::new();
    let out = run_block_with_facts(
        vec![while_loop(vec![let_stmt(
            5,
            call_fn(9, vec![local(0), local(1)]),
        )])],
        &purity,
        &may_throw,
    );
    assert_eq!(out.len(), 1, "nothing hoisted: callee not proven pure");
}

/// A callee proven pure but present in `may_throw` must not hoist —
/// moving it ahead of the loop could surface its exception at the
/// wrong point (before a guard the loop body would have run first).
#[test]
fn test_pure_but_throwing_call_not_hoisted() {
    let (purity, mut may_throw) = pure_facts(9);
    may_throw.insert(FunctionId::new(9));
    let out = run_block_with_facts(
        vec![while_loop(vec![let_stmt(
            5,
            call_fn(9, vec![local(0), local(1)]),
        )])],
        &purity,
        &may_throw,
    );
    assert_eq!(out.len(), 1, "nothing hoisted: callee may throw");
}

/// A pure call whose argument is itself loop-variant must not hoist —
/// `operands_all_external` still gates the call's operands.
#[test]
fn test_pure_call_with_variant_arg_not_hoisted() {
    let (purity, may_throw) = pure_facts(9);
    let out = run_block_with_facts(
        vec![while_loop(vec![
            let_stmt(5, call_fn(9, vec![local(0), local(1)])),
            assign_stmt(0, local(1)),
        ])],
        &purity,
        &may_throw,
    );
    assert_eq!(out.len(), 1, "nothing hoisted: arg 0 is reassigned");
}

/// The callee every trapping-call test names.
const QUOTIENT_FN: u32 = 9;

/// `purity` stamping [`QUOTIENT_FN`] pure, and a `may_trap` set holding it: a
/// pure function whose body divides by a parameter.
fn quotient_facts() -> (HashMap<FunctionId, PurityInfo>, HashSet<FunctionId>) {
    let (purity, _) = pure_facts(QUOTIENT_FN);
    (purity, HashSet::from([FunctionId::new(QUOTIENT_FN)]))
}

/// `while (..) { let x = quotient(a, b); }` — the loop may run zero times, so
/// lifting the call would raise a division abort for a program that never
/// evaluated it.
#[test]
fn test_pure_call_that_may_trap_stays_in_a_loop_that_may_run_zero_times() {
    let (purity, may_trap) = quotient_facts();
    let out = run_block_with_trapping_callees(
        vec![while_loop(vec![let_stmt(
            5,
            call_fn(QUOTIENT_FN, vec![local(0), local(1)]),
        )])],
        &purity,
        &may_trap,
    );
    assert_eq!(out.len(), 1, "the call stays, got {out:#?}");
}

/// `do { if (..) break; let x = quotient(a, b); } while (..)` — the break may
/// leave before the call ever runs, so the abort must not precede it.
#[test]
fn test_pure_call_that_may_trap_stays_behind_a_leading_break() {
    let (purity, may_trap) = quotient_facts();
    let break_in_if = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: local(98),
            then_block: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Break, Span::new(0, 1))],
                Span::new(0, 1),
            ),
            else_arm: None,
        }),
        Span::new(0, 1),
    );
    let out = run_block_with_trapping_callees(
        vec![do_while_loop(vec![
            break_in_if,
            let_stmt(5, call_fn(QUOTIENT_FN, vec![local(0), local(1)])),
        ])],
        &purity,
        &may_trap,
    );
    assert_eq!(out.len(), 1, "the call stays, got {out:#?}");
}

/// The same call as the first statement of a `do-while`: it runs first on the
/// first iteration, so the abort fires at the same point of the run, once.
#[test]
fn test_pure_call_that_may_trap_hoists_from_the_start_of_a_do_while() {
    let (purity, may_trap) = quotient_facts();
    let out = run_block_with_trapping_callees(
        vec![do_while_loop(vec![let_stmt(
            5,
            call_fn(QUOTIENT_FN, vec![local(0), local(1)]),
        )])],
        &purity,
        &may_trap,
    );
    assert_eq!(out.len(), 2, "hoisted call + do-while, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
}

/// A pure callee that cannot abort hoists out of a loop that may run zero times.
#[test]
fn test_pure_call_that_cannot_trap_hoists_from_a_loop_that_may_run_zero_times() {
    let (purity, _) = quotient_facts();
    let out = run_block_with_trapping_callees(
        vec![while_loop(vec![let_stmt(
            5,
            call_fn(QUOTIENT_FN, vec![local(0), local(1)]),
        )])],
        &purity,
        &HashSet::new(),
    );
    assert_eq!(out.len(), 2, "hoisted call + while, got {out:#?}");
}

// ── hoisting a buried invariant sub-expression ───────────────────

fn add(a: HirExpr, b: HirExpr) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(a),
            rhs: Box::new(b),
            unified_ty: HirType::I32,
            exactness: OverflowSafety::of(ArithOverflow::Wrapping),
        }),
    )
}

/// `while (..) { let y = w*h + i; i = i+1; }` — `w*h` is invariant but
/// buried inside `+ i`, so the whole `let` fails `operands_all_external`
/// and stays; LICM instead extracts `w*h` into a fresh preheader temp
/// and leaves `let y = _licm + i;` behind.
#[test]
fn test_invariant_subexpr_extracted_from_a_larger_variant_term() {
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, add(mul(local(0), local(1)), local(2))),
        assign_stmt(2, local(2)),
    ])]);
    assert_eq!(out.len(), 2, "hoisted temp + while, got {out:#?}");
    assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    let HirStmtKind::While(w) = &out[1].kind else {
        panic!("expected while");
    };
    assert_eq!(w.body.stmts.len(), 2, "the let + reassignment stay");
    let HirStmtKind::VariableDecl(vd) = &w.body.stmts[0].kind else {
        panic!("expected let");
    };
    let HirExprKind::ArithBinary(ab) = &vd.init.as_ref().expect("has init").kind else {
        panic!("expected add");
    };
    assert!(
        matches!(ab.lhs.kind, HirExprKind::Local(_)),
        "w*h replaced by the hoisted temp read, got {:#?}",
        ab.lhs
    );
    assert!(
        matches!(ab.rhs.kind, HirExprKind::Local(id) if id == LocalId::new(2)),
        "the variant operand is untouched"
    );
}

/// Control: `let sq = i*i;` looks like a candidate, but reads only
/// the loop-mutated counter `i` on both sides — nothing is invariant,
/// nothing hoists or extracts, whole or buried.
#[test]
fn test_wholly_variant_product_is_never_extracted() {
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, mul(local(2), local(2))),
        assign_stmt(2, local(2)),
    ])]);
    assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
    let HirStmtKind::While(w) = &out[0].kind else {
        panic!("expected while");
    };
    assert_eq!(w.body.stmts.len(), 2, "both statements stay untouched");
    let HirStmtKind::VariableDecl(vd) = &w.body.stmts[0].kind else {
        panic!("expected let");
    };
    assert!(
        matches!(
            &vd.init.as_ref().expect("has init").kind,
            HirExprKind::ArithBinary(_)
        ),
        "the product is never rewritten into a hoisted temp read"
    );
}

// ── declines that a hoist would turn into a speculated trap or a stale read ──

fn int_lit(v: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

fn binop(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }),
    )
}

/// `arr[k]` over a bounds-checked receiver, as a read expression.
fn index_read(recv_id: u32, idx_id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::new(0, 1),
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local(recv_id)),
            idx: Box::new(local(idx_id)),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    )
}

fn expr_stmt(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), Span::new(0, 1))
}

/// `while (..) { let x = arr[k]; }` — the bounds check aborts on a bad
/// index, and a zero-trip loop never reaches it, so the read must stay in
/// the body. The `obj.scale` twin cannot trap and does lift.
#[test]
fn test_invariant_index_read_stays_because_the_loop_may_not_run() {
    let kept = run_block(vec![while_loop(vec![let_stmt(5, index_read(0, 1))])]);
    assert_eq!(kept.len(), 1, "the checked read stays, got {kept:#?}");
    let lifted = run_block(vec![while_loop(vec![let_stmt(5, field_of(obj_local(0)))])]);
    assert_eq!(lifted.len(), 2, "the field read lifts, got {lifted:#?}");
}

/// `a / b` traps when `b` is zero and the loop may run zero times, so the
/// division stays. `a / 8` cannot trap and lifts.
#[test]
fn test_invariant_integer_division_by_runtime_divisor_stays_in_the_loop() {
    let kept = run_block(vec![while_loop(vec![let_stmt(
        5,
        binop(ArithOp::Div, local(0), local(1)),
    )])]);
    assert_eq!(kept.len(), 1, "the runtime division stays, got {kept:#?}");
    let lifted = run_block(vec![while_loop(vec![let_stmt(
        5,
        binop(ArithOp::Div, local(0), int_lit(8)),
    )])]);
    assert_eq!(
        lifted.len(),
        2,
        "the literal division lifts, got {lifted:#?}"
    );
}

/// `let y = a / b + i;` with `i` reassigned: the quotient is buried in a
/// variant term, and the extractor would move it ahead of a loop that may
/// never run. The `a / 8` twin is extracted, proving the search does reach
/// a division.
#[test]
fn test_invariant_division_buried_in_a_variant_term_is_not_extracted() {
    let kept = run_block(vec![while_loop(vec![
        let_stmt(5, add(binop(ArithOp::Div, local(0), local(1)), local(2))),
        assign_stmt(2, local(2)),
    ])]);
    assert_eq!(kept.len(), 1, "nothing extracted, got {kept:#?}");
    let extracted = run_block(vec![while_loop(vec![
        let_stmt(5, add(binop(ArithOp::Div, local(0), int_lit(8)), local(2))),
        assign_stmt(2, local(2)),
    ])]);
    assert_eq!(
        extracted.len(),
        2,
        "the literal quotient is extracted, got {extracted:#?}"
    );
}

/// `for (let k = …; ; x = x + 1) { let p = a * b; }` where the update
/// reassigns the operand `a`: the body's product is not invariant across
/// the update. The twin retargets the update at the counter alone, and the
/// product lifts.
#[test]
fn test_forloop_update_reassigning_an_operand_blocks_hoist() {
    let init = let_stmt(7, mul(local(0), local(0)));
    let kept = run_block(vec![for_loop(
        Some(init.clone()),
        Some(assign_expr(0, local(9))),
        vec![let_stmt(5, mul(local(0), local(1)))],
    )]);
    assert_eq!(kept.len(), 1, "the update writes a, got {kept:#?}");
    let lifted = run_block(vec![for_loop(
        Some(init),
        Some(assign_expr(7, local(9))),
        vec![let_stmt(5, mul(local(0), local(1)))],
    )]);
    assert_eq!(
        lifted.len(),
        2,
        "the counter-only update lifts, got {lifted:#?}"
    );
}

/// `x` is address-taken in an enclosing scope, and the body makes an opaque
/// call that may write through that address. The product reads `x`, so it
/// stays. The twin makes the call pure: nothing in the body writes memory,
/// and the product lifts.
#[test]
fn test_pure_init_reading_address_taken_local_stays_when_body_calls() {
    let addr_of_x = || {
        let mut addr = AddressTaken::default();
        addr.locals.insert(LocalId::new(0));
        addr
    };
    let purity = HashMap::new();
    let may_throw = HashSet::new();
    let kept = run_block_with_facts_and_addr(
        vec![while_loop(vec![
            expr_stmt(call_fn(9, Vec::new())),
            let_stmt(5, mul(local(0), local(1))),
        ])],
        &purity,
        &may_throw,
        addr_of_x(),
    );
    assert_eq!(
        kept.len(),
        1,
        "the opaque call may store to x, got {kept:#?}"
    );

    let (purity, may_throw) = pure_facts(9);
    let lifted = run_block_with_facts_and_addr(
        vec![while_loop(vec![
            expr_stmt(call_fn(9, Vec::new())),
            let_stmt(5, mul(local(0), local(1))),
        ])],
        &purity,
        &may_throw,
        addr_of_x(),
    );
    assert_eq!(
        lifted.len(),
        2,
        "the pure call writes nothing, got {lifted:#?}"
    );
}

/// The output of a first pass is a fixed point: the extracted temporary is a
/// bare read, which is never an invariant computation of its own, so a
/// second pass moves nothing further.
#[test]
fn test_licm_second_pass_moves_nothing_after_subexpr_extraction() {
    let input = vec![while_loop(vec![
        let_stmt(5, add(mul(local(0), local(1)), local(2))),
        assign_stmt(2, local(2)),
    ])];
    let once = run_block(input);
    assert_eq!(once.len(), 2, "first pass extracts w*h, got {once:#?}");
    let twice = run_block(once.clone());
    assert_eq!(twice.len(), 2, "second pass moves nothing, got {twice:#?}");
    let HirStmtKind::While(w) = &twice[1].kind else {
        panic!("expected while");
    };
    assert_eq!(w.body.stmts.len(), 2, "the let and the reassignment stay");
}

// ── statement-level writes ──────────────────────────────────────

/// `dst[lo..hi] = src[lo..hi]` as the bulk statement `array_idioms` leaves
/// behind: a store through `dst` that carries no `Assign` for the
/// expression walk to find.
fn array_copy_stmt(dst: u32, src: u32) -> HirStmt {
    HirStmt::new(
        HirStmtKind::ArrayCopy(HirArrayCopyStmt {
            dst: local(dst),
            src: local(src),
            elem_ty: HirType::I32,
            range: axle_hir::expr::HirRangeBinary {
                inclusive: false,
                lo: Box::new(local(7)),
                hi: Box::new(local(8)),
                signedness: Default::default(),
            },
            lower_mode: axle_hir_core::verdict::ArrayBulkMode::RuntimeIntrinsic,
            bounds: axle_hir_core::verdict::BulkBounds::Proven,
        }),
        Span::new(0, 1),
    )
}

/// A body whose only write is a bulk copy still vetoes the load hoist: the
/// destination may be the very storage `obj.f` reads.
#[test]
fn test_invariant_load_stays_when_the_body_bulk_copies() {
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, field_of(obj_local(0))),
        array_copy_stmt(9, 8),
    ])]);
    assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
}

/// A compiler-inserted release frees storage the load may have read.
#[test]
fn test_invariant_load_stays_when_the_body_frees() {
    let free = HirStmt::new(HirStmtKind::Free(local(9)), Span::new(0, 1));
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, field_of(obj_local(0))),
        free,
    ])]);
    assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
}

/// Control: a body of statements that only sequence (a nested block holding
/// a local assignment) writes no memory, so the load still lifts.
#[test]
fn test_invariant_load_hoists_past_a_block_that_writes_only_locals() {
    let nested = HirStmt::new(
        HirStmtKind::Block(HirBlock::new(
            vec![assign_stmt(3, local(4))],
            Span::new(0, 1),
        )),
        Span::new(0, 1),
    );
    let out = run_block(vec![while_loop(vec![
        let_stmt(5, field_of(obj_local(0))),
        nested,
    ])]);
    assert_eq!(out.len(), 2, "hoisted let + while, got {out:#?}");
}
