//! Unit coverage for the termination / forward-progress proofs.
//!
//! Each test builds a whole program by hand and reads the stamp back, so it
//! pins one clause of one proof. Both proofs are one-sided — a `false` only
//! forfeits an attribute, a `true` is a claim the optimiser acts on — so the
//! cases that matter are the ones asserting a `false`.

use std::collections::HashSet;

use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::analysis::TerminationInfo;
use axle_hir::naming::{ctor_of, dtor_of};
use axle_hir::{
    ArithOp, CmpOp, HirAllocStrategy, HirAllocation, HirArithBinary, HirAssignExpr, HirBlock,
    HirCallExpr, HirCallTarget, HirCmpBinary, HirExpr, HirExprKind, HirForLoopStmt, HirIncDecExpr,
    HirLValue, HirLoopMeta, HirNodeId, HirStmt, HirStmtKind, HirType, HirTypeDef, HirVariableDecl,
    HirWhileStmt, IncDecOp, LocalId, ScalarSignedness,
};
use axle_hir::{FunctionId, HirFunction, HirProgram, TypeId};

use super::compute::{will_return_fixpoint, LocalTermination};
use super::*;

fn sp() -> Span {
    Span::dummy()
}

fn node(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, kind)
}

fn local(id: u32) -> HirExpr {
    node(HirExprKind::Local(LocalId::new(id)))
}

fn int_lit(v: i128) -> HirExpr {
    node(HirExprKind::IntLiteral(v))
}

fn cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    node(HirExprKind::CmpBinary(HirCmpBinary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        unified_ty: HirType::I32,
        signedness: ScalarSignedness::Signed,
    }))
}

fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    node(HirExprKind::ArithBinary(HirArithBinary {
        div: Default::default(),
        op: ArithOp::Add,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        unified_ty: HirType::I32,
        signedness: ScalarSignedness::Signed,
        exactness: Default::default(),
    }))
}

fn incdec(id: u32) -> HirExpr {
    node(HirExprKind::IncDec(HirIncDecExpr {
        target: HirLValue::Local(LocalId::new(id)),
        op: IncDecOp::PostInc,
    }))
}

fn assign(id: u32, value: HirExpr) -> HirExpr {
    node(HirExprKind::Assign(HirAssignExpr {
        target: HirLValue::Local(LocalId::new(id)),
        value: Box::new(value),
    }))
}

/// A direct call to the free function `callee`.
fn call(callee: u32) -> HirExpr {
    node(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(callee)),
        args: vec![],
        callee_span: sp(),
        effect: Default::default(),
    }))
}

fn decl_i(id: u32) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(id),
            name: format!("i{id}"),
            ty: HirType::I32,
            init: Some(int_lit(0)),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

/// A counted `for (let i = 0; i < bound; update) { body }`.
fn counted_for(bound: HirExpr, update: HirExpr, body: Vec<HirStmt>) -> HirForLoopStmt {
    HirForLoopStmt {
        init: Some(Box::new(decl_i(0))),
        condition: Some(cmp(CmpOp::Less, local(0), bound)),
        update: Some(update),
        body: HirBlock::new(body, sp()),
        meta: HirLoopMeta::default(),
        bounds_prechecks: Vec::new(),
    }
}

fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, sp())
}

/// An empty `while (true) { }` — genuinely infinite, no observable effect.
fn spin_forever() -> HirStmt {
    stmt(HirStmtKind::While(HirWhileStmt {
        condition: node(HirExprKind::BoolLiteral(true)),
        body: HirBlock::new(vec![], sp()),
        bounds_prechecks: Vec::new(),
        meta: HirLoopMeta::default(),
    }))
}

fn func_id(id: u32, body: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        id: FunctionId::new(id),
        name: format!("f{id}"),
        return_type: HirType::Unit,
        body: HirBlock::new(body, sp()),
        span: sp(),
        ..Default::default()
    }
}

fn func(body: Vec<HirStmt>) -> HirFunction {
    func_id(0, body)
}

/// Run the whole-program pass and read back one function's stamp. An
/// absent entry means the default (nothing proven), which is what
/// `compute` elides.
fn info_of(funcs: Vec<HirFunction>, id: u32) -> TerminationInfo {
    let mut p = HirProgram::default();
    p.functions = funcs;
    compute(&mut p);
    p.termination
        .get(&FunctionId::new(id))
        .copied()
        .unwrap_or_default()
}

/// The full happy path: a function whose only loop is a bounded
/// `for (let i = 0; i < n; i++)` must be stamped `must_progress = true`
/// even though `will_return` stays false (the loop denies the
/// will-return proof).
#[test]
fn test_classify_bounded_counted_for_progresses_without_will_return() {
    let fl = counted_for(local(5), incdec(0), vec![]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.will_return, "a loop denies the will-return proof");
    assert!(
        info.must_progress,
        "a bounded counted for makes forward progress"
    );
}

/// `i = i + 1` update — the canonical Axle idiom — must also count as a
/// unit step.
#[test]
fn test_classify_counted_for_assign_step_progresses() {
    let fl = counted_for(local(5), assign(0, add(local(0), int_lit(1))), vec![]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(info.must_progress);
}

/// `while (true) {}` with no observable effect is genuinely infinite:
/// `must_progress` MUST stay false, or LLVM would delete the loop.
#[test]
fn test_classify_while_true_empty_is_not_progressing() {
    let info = info_of(vec![func(vec![spin_forever()])], 0);
    assert!(!info.will_return);
    assert!(
        !info.must_progress,
        "an infinite side-effect-free loop must never be stamped progressing"
    );
}

/// A bounded `for` whose bound is rebound in the body (`n = n + 1`) can
/// outrun the induction — not provably terminating.
#[test]
fn test_classify_counted_for_moving_bound_is_not_progressing() {
    let bump_n = stmt(HirStmtKind::Expression(assign(
        9,
        add(local(9), int_lit(1)),
    )));
    let fl = counted_for(local(9), incdec(0), vec![bump_n]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// `for (let i = 0; i <= n; i++)` — a non-strict bound at the type
/// maximum wraps past it forever. Rejected.
#[test]
fn test_classify_counted_for_non_strict_le_is_not_progressing() {
    let mut fl = counted_for(local(5), incdec(0), vec![]);
    fl.condition = Some(cmp(CmpOp::LessEq, local(0), local(5)));
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// A bounded outer `for` that nests a `while (true)` must fall back to
/// the safe default — the inner loop is unproven.
#[test]
fn test_classify_bounded_for_nesting_infinite_while_is_not_progressing() {
    let fl = counted_for(local(5), incdec(0), vec![spin_forever()]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// A bounded `for` whose body calls another function must NOT be stamped
/// `must_progress` — even when that callee is itself proven to return.
/// The callee could still run arbitrarily long, and the shape is not the
/// vectorisable one the attribute serves.
#[test]
fn test_classify_bounded_for_with_call_in_body_is_not_progressing() {
    let leaf = func_id(1, vec![stmt(HirStmtKind::Return(None))]);
    let fl = counted_for(
        local(5),
        incdec(0),
        vec![stmt(HirStmtKind::Expression(call(1)))],
    );
    let caller = func_id(0, vec![stmt(HirStmtKind::ForLoop(fl))]);
    let info = info_of(vec![caller, leaf], 0);
    assert!(
        !info.must_progress,
        "a call inside a bounded loop bars must_progress"
    );
}

/// A loop-free non-recursive body keeps `must_progress == will_return`
/// (both true) — the decoupling never regresses the base case.
#[test]
fn test_classify_loop_free_body_keeps_both_true() {
    let info = info_of(
        vec![func(vec![stmt(HirStmtKind::Return(Some(int_lit(0))))])],
        0,
    );
    assert!(info.will_return && info.must_progress);
}

/// A bound whose address is taken is an untrackable store channel — the
/// counted proof must refuse it.
#[test]
fn test_classify_counted_for_addr_taken_bound_is_not_progressing() {
    let take_addr = stmt(HirStmtKind::Expression(node(HirExprKind::AddrOf(
        Box::new(local(5)),
    ))));
    let fl = counted_for(local(5), incdec(0), vec![]);
    let info = info_of(
        vec![func(vec![take_addr, stmt(HirStmtKind::ForLoop(fl))])],
        0,
    );
    assert!(!info.must_progress);
}

/// Direct self-recursion is unbounded: neither proof may hold.
#[test]
fn test_classify_self_recursive_proves_nothing() {
    let f = func_id(0, vec![stmt(HirStmtKind::Expression(call(0)))]);
    let info = info_of(vec![f], 0);
    assert!(!info.will_return);
    assert!(!info.must_progress);
}

/// `a() → b() → a()`: neither body has a loop or a *self* call, so a
/// purely local proof stamps both `will_return` and `must_progress` — and
/// LLVM then deletes the recursion. The least fixpoint must leave both
/// members unproven.
#[test]
fn test_classify_mutual_recursion_proves_nothing() {
    let a = func_id(0, vec![stmt(HirStmtKind::Expression(call(1)))]);
    let b = func_id(1, vec![stmt(HirStmtKind::Expression(call(0)))]);
    let funcs = vec![a, b];
    for id in [0, 1] {
        let info = info_of(funcs.clone(), id);
        assert!(
            !info.will_return,
            "f{id}: mutual recursion never returns — its callers must not be proven"
        );
        assert!(
            !info.must_progress,
            "f{id}: mutual recursion makes no forward progress"
        );
    }
}

/// An acyclic call into a callee that never returns: `a()` is itself
/// loop-free, so a local proof stamps it. The callee gate must deny both
/// proofs — the always-inliner pulls `spin`'s infinite loop into `a`, and
/// a surviving proof there deletes it under `mustprogress`.
#[test]
fn test_classify_caller_of_non_returning_callee_proves_nothing() {
    let spin = func_id(1, vec![spin_forever()]);
    let a = func_id(0, vec![stmt(HirStmtKind::Expression(call(1)))]);
    let info = info_of(vec![a, spin], 0);
    assert!(
        !info.will_return,
        "the callee never returns, so neither does a"
    );
    assert!(!info.must_progress);
}

/// The gate must not over-correct: a chain of loop-free callees stays
/// fully proven, so the attributes survive wherever they are true.
#[test]
fn test_classify_acyclic_loop_free_chain_stays_proven() {
    let leaf = func_id(2, vec![stmt(HirStmtKind::Return(None))]);
    let mid = func_id(1, vec![stmt(HirStmtKind::Expression(call(2)))]);
    let top = func_id(0, vec![stmt(HirStmtKind::Expression(call(1)))]);
    let funcs = vec![top, mid, leaf];
    for id in [0, 1, 2] {
        let info = info_of(funcs.clone(), id);
        assert!(
            info.will_return,
            "f{id}: an acyclic loop-free chain returns"
        );
        assert!(info.must_progress, "f{id}: and it makes forward progress");
    }
}

/// A caller whose only callee is a *bounded-loop* function: the callee is
/// not proven to return, so the caller cannot be either. Its own bounded
/// counted loop still progresses, but the unproven callee denies that
/// too — the conservative direction.
#[test]
fn test_classify_caller_of_bounded_loop_callee_is_not_proven() {
    let fl = counted_for(local(5), incdec(0), vec![]);
    let looper = func_id(1, vec![stmt(HirStmtKind::ForLoop(fl))]);
    let caller = func_id(0, vec![stmt(HirStmtKind::Expression(call(1)))]);
    let info = info_of(vec![caller, looper], 0);
    assert!(!info.will_return);
    assert!(!info.must_progress);
}

/// A `extern "C"` declaration has no Axle body to walk, so the fixpoint
/// seeds it as proven: its caller keeps both attributes. Denying it
/// instead would forfeit the proof on anything that transitively
/// reaches `Console::println` — i.e. every real program.
#[test]
fn test_classify_caller_of_native_leaf_stays_proven() {
    let mut native = func_id(1, vec![]);
    native.is_native = true;
    let caller = func_id(0, vec![stmt(HirStmtKind::Expression(call(1)))]);
    let info = info_of(vec![caller, native], 0);
    assert!(info.will_return, "a native leaf is assumed to return");
    assert!(info.must_progress);
}

/// An opaque target (an indirect call through a function pointer — any
/// body at all could sit behind it) cannot be proven, so it denies both
/// proofs exactly like an unproven user callee.
#[test]
fn test_classify_opaque_call_target_proves_nothing() {
    let opaque = node(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Indirect(Box::new(local(3))),
        args: vec![],
        callee_span: sp(),
        effect: Default::default(),
    }));
    let f = func_id(0, vec![stmt(HirStmtKind::Expression(opaque))]);
    let info = info_of(vec![f], 0);
    assert!(!info.will_return);
    assert!(!info.must_progress);
}

/// The fixpoint adapter itself, over a recursion + loop fixture: a
/// self-recursive body (f0) and a body with a loop (f1) never enter the
/// proven set; a loop-free leaf (f2) and a caller forwarding to it (f3)
/// do — and the native leaf (f4) is seeded proven. The kernel proves the
/// convergence; this locks the candidate universe, the admission
/// predicate, and the raw-id keying.
#[test]
fn test_will_return_fixpoint_result_equals_expected_set() {
    let user = |has_loop: bool, callees: &[u32]| LocalTermination {
        has_loop,
        callees: callees.iter().map(|&c| FunctionId::new(c)).collect(),
        ..Default::default()
    };
    let locals = vec![
        (FunctionId::new(0), user(false, &[0])), // self-recursive → never proven
        (FunctionId::new(1), user(true, &[])),   // has a loop → never proven
        (FunctionId::new(2), user(false, &[])),  // loop-free leaf → proven
        (FunctionId::new(3), user(false, &[2])), // forwards to f2 → proven once f2 is
        (FunctionId::new(5), user(false, &[4])), // forwards to the native leaf → proven
    ];
    let natives = HashSet::from([FunctionId::new(4)]);

    let proven = will_return_fixpoint(&locals, natives);

    assert_eq!(proven, HashSet::from([2, 3, 4, 5]));
}

/// A minimal class type def named `name`, enough for the ctor/dtor name
/// index to key `<name>::__ctor` / `<name>::__dtor` off it.
fn class_def(name: &str) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: vec![],
        fields: vec![],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: sp(),
        facts: Default::default(),
    }
}

/// A `new`-style heap allocation of the class `ty` — the shape
/// `allocation_ctor_type` recovers the implicit constructor edge from.
fn heap_alloc(ty: TypeId) -> HirExpr {
    node(HirExprKind::HeapAlloc(HirAllocation {
        escape: Default::default(),
        ctor: Default::default(),
        ctor_fid: None,
        ty,
        args: vec![],
        strategy: HirAllocStrategy::default(),
        unwind: Default::default(),
    }))
}

fn termination_of(p: &HirProgram, id: u32) -> TerminationInfo {
    p.termination
        .get(&FunctionId::new(id))
        .copied()
        .unwrap_or_default()
}

/// A class `Cell` with a destructor that never returns (`while (true) {}`).
/// A caller whose only "call" is `Cell`'s scope-exit `StackDtor` must NOT
/// be stamped `will_return`: codegen emits a direct `Cell::__dtor(ptr)`
/// call and that destructor spins forever. Without the dtor-edge routing
/// the caller looks loop-free and call-free, so it would be wrongly proven
/// — and LLVM would treat the call as returning.
#[test]
fn test_classify_caller_of_infinite_stack_dtor_is_not_will_return() {
    let mut p = HirProgram::default();
    let cell = p.push_type(class_def("Cell"));
    let mut dtor = func_id(1, vec![spin_forever()]);
    dtor.name = dtor_of("Cell");
    let caller = func_id(
        0,
        vec![stmt(HirStmtKind::StackDtor {
            class: cell,
            ptr: local(0),
        })],
    );
    p.functions = vec![caller, dtor];
    compute(&mut p);
    assert!(
        !termination_of(&p, 0).will_return,
        "a StackDtor running an infinite destructor must deny will_return"
    );
}

/// The dtor edge must not over-deny: a resolved, proven-returning
/// destructor (`Cell::__dtor` is a loop-free leaf here) keeps the
/// `StackDtor` caller's `will_return`.
#[test]
fn test_classify_caller_of_finite_stack_dtor_stays_will_return() {
    let mut p = HirProgram::default();
    let cell = p.push_type(class_def("Cell"));
    let mut dtor = func_id(1, vec![stmt(HirStmtKind::Return(None))]);
    dtor.name = dtor_of("Cell");
    let caller = func_id(
        0,
        vec![stmt(HirStmtKind::StackDtor {
            class: cell,
            ptr: local(0),
        })],
    );
    p.functions = vec![caller, dtor];
    compute(&mut p);
    assert!(
        termination_of(&p, 0).will_return,
        "a proven destructor keeps the StackDtor caller's proof"
    );
}

/// `new Point()` with a loop-free constructor keeps `will_return`: the
/// allocation's ctor edge resolves to `Point::__ctor` (a proven leaf)
/// instead of an opaque call. Without the resolution the allocation is an
/// opaque edge and every allocating function forfeits its proof.
#[test]
fn test_classify_new_object_loop_free_ctor_stays_will_return() {
    let mut p = HirProgram::default();
    let point = p.push_type(class_def("Point"));
    let mut ctor = func_id(1, vec![stmt(HirStmtKind::Return(None))]);
    ctor.name = ctor_of("Point");
    let caller = func_id(0, vec![stmt(HirStmtKind::Expression(heap_alloc(point)))]);
    p.functions = vec![caller, ctor];
    compute(&mut p);
    assert!(
        termination_of(&p, 0).will_return,
        "a `new Point()` with a loop-free ctor keeps will_return (resolved, not opaque)"
    );
}

/// The `new Foo()` ctor edge is a real edge fed to the fixpoint, not a
/// blanket grant: an infinite `Point::__ctor` denies the allocating
/// caller's proof.
#[test]
fn test_classify_new_object_infinite_ctor_denies_will_return() {
    let mut p = HirProgram::default();
    let point = p.push_type(class_def("Point"));
    let mut ctor = func_id(1, vec![spin_forever()]);
    ctor.name = ctor_of("Point");
    let caller = func_id(0, vec![stmt(HirStmtKind::Expression(heap_alloc(point)))]);
    p.functions = vec![caller, ctor];
    compute(&mut p);
    assert!(
        !termination_of(&p, 0).will_return,
        "an infinite constructor denies the allocating caller's proof"
    );
}
