//! Unit coverage for the termination / forward-progress proofs.
//!
//! Each test builds a whole program by hand and reads the stamp back, so it
//! pins one clause of one proof. Both proofs are one-sided — a `false` only
//! forfeits an attribute, a `true` is a claim the optimiser acts on — so the
//! cases that matter are the ones asserting a `false`.

use std::collections::HashSet;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{BuiltinId, FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::naming::{ctor_of, dtor_of};
use axle_hir_core::ops::{ArithOp, CmpOp, IncDecOp};
use axle_hir_core::positions::{FieldIndex, TraitMethodIndex};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{HirAllocStrategy, TerminationInfo};

use axle_hir::expr::{
    HirAllocation, HirArithBinary, HirAssignExpr, HirCallExpr, HirCallTarget, HirCmpBinary,
    HirExpr, HirExprKind, HirFieldExpr, HirIncDecExpr, HirLValue,
};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef, TraitBoxRow};
use axle_hir::stmt::{
    HirBlock, HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirLoopMeta, HirStmt,
    HirStmtKind, HirVariableDecl, HirWhileStmt,
};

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
        exactness: Default::default(),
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

    assert_eq!(proven, HashSet::from([2, 3, 4, 5].map(FunctionId::new)));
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

/// `i--` on `id`: the unit decrement a `Down` counted loop steps by.
fn decdec(id: u32) -> HirExpr {
    node(HirExprKind::IncDec(HirIncDecExpr {
        exactness: Default::default(),
        target: HirLValue::Local(LocalId::new(id)),
        op: IncDecOp::PostDec,
    }))
}

fn param_at(id: u32) -> HirExpr {
    node(HirExprKind::Param(ParamId::new(id)))
}

/// A `Down` loop `for (…; i > 0; i--)` is the mirror of the proven `Up` shape:
/// it steps toward a fixed bound, so it must progress too.
#[test]
fn test_classify_counted_for_down_step_progresses() {
    let mut fl = counted_for(int_lit(0), decdec(0), vec![]);
    fl.condition = Some(cmp(CmpOp::Greater, local(0), int_lit(0)));
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(
        info.must_progress,
        "a decrement toward a fixed bound progresses"
    );
    assert!(
        !info.will_return,
        "a loop still denies the will-return proof"
    );
}

/// `for (…; i < 10; i--)` moves away from its bound. The step is the wrong
/// unit for an `Up` loop, so the loop is not proven.
#[test]
fn test_classify_counted_for_step_away_from_bound_is_not_progressing() {
    let fl = counted_for(int_lit(10), decdec(0), vec![]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// `i = 1 - i` alternates 0, 1, 0, … forever under `i < 10`. Its update reads
/// as no unit step, so the loop must not be proven.
#[test]
fn test_classify_counted_for_reflected_step_one_minus_i_is_not_progressing() {
    let reflected = node(HirExprKind::Assign(HirAssignExpr {
        target: HirLValue::Local(LocalId::new(0)),
        value: Box::new(node(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Sub,
            lhs: Box::new(int_lit(1)),
            rhs: Box::new(local(0)),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }))),
    }));
    let fl = counted_for(int_lit(10), reflected, vec![]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// `for (…; i != 9; i = i + 2)` keeps the parity of its start, so it never
/// equals the odd bound. Only a strict `<` / `>` is accepted as a guard.
#[test]
fn test_classify_counted_for_not_equal_guard_is_not_progressing() {
    let mut fl = counted_for(int_lit(9), assign(0, add(local(0), int_lit(2))), vec![]);
    fl.condition = Some(cmp(CmpOp::NotEq, local(0), int_lit(9)));
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// `i++` in the body rebinds the induction the header is meant to own, so the
/// header step alone does not bound the iteration.
#[test]
fn test_classify_counted_for_induction_rebound_in_body_is_not_progressing() {
    let fl = counted_for(
        local(5),
        incdec(0),
        vec![stmt(HirStmtKind::Expression(incdec(0)))],
    );
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// `&i` inside the loop hands out a store channel the structural check cannot
/// follow, so the induction is not trusted even though the body never assigns it.
#[test]
fn test_classify_counted_for_induction_address_taken_in_body_is_not_progressing() {
    let take = stmt(HirStmtKind::Expression(node(HirExprKind::AddrOf(
        Box::new(local(0)),
    ))));
    let fl = counted_for(local(5), incdec(0), vec![take]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// A parameter bound that the body never writes and never has its address taken
/// is invariant, so `for (…; i < n; i++)` with `n` a parameter progresses.
#[test]
fn test_classify_counted_for_param_bound_progresses() {
    let fl = counted_for(param_at(0), incdec(0), vec![]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(
        info.must_progress,
        "an unwritten parameter bound is invariant"
    );
}

/// The same parameter bound, rewritten in the body: the bound moves under the
/// loop, so the loop must not be proven.
#[test]
fn test_classify_counted_for_param_bound_rewritten_in_body_is_not_progressing() {
    let rewrite = stmt(HirStmtKind::Expression(node(HirExprKind::Assign(
        HirAssignExpr {
            target: HirLValue::Param(ParamId::new(0)),
            value: Box::new(int_lit(0)),
        },
    ))));
    let fl = counted_for(param_at(0), incdec(0), vec![rewrite]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// A bound read through a field is not a scalar root the proof can track: a
/// body that grows that field through a pointer would outrun the induction.
#[test]
fn test_classify_counted_for_field_bound_is_not_progressing() {
    let bound = node(HirExprKind::Field(HirFieldExpr::new(
        Box::new(param_at(0)),
        FieldIndex::new(0),
        TypeId::new(1),
    )));
    let grow = stmt(HirStmtKind::Expression(node(HirExprKind::IncDec(
        HirIncDecExpr {
            exactness: Default::default(),
            target: HirLValue::Field {
                receiver: Box::new(param_at(0)),
                index: FieldIndex::new(0),
                origin: TypeId::new(1),
                bytes: Default::default(),
            },
            op: IncDecOp::PostInc,
        },
    ))));
    let fl = counted_for(bound, incdec(0), vec![grow]);
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

/// `do { } while (true)` is a loop of unproven progress: it denies both proofs.
#[test]
fn test_classify_do_while_true_denies_will_return() {
    let spin = stmt(HirStmtKind::DoWhile(HirDoWhileStmt {
        body: HirBlock::new(vec![], sp()),
        condition: node(HirExprKind::BoolLiteral(true)),
        meta: HirLoopMeta::default(),
    }));
    let info = info_of(vec![func(vec![spin])], 0);
    assert!(!info.will_return, "a loop denies the will-return proof");
    assert!(
        !info.must_progress,
        "an unbounded do-while is not progressing"
    );
}

/// A `for x of …` loop is never classified as a counted loop, so it denies the
/// will-return proof and makes no progress claim.
#[test]
fn test_classify_for_of_loop_denies_will_return() {
    let each = stmt(HirStmtKind::ForOf(HirForOfStmt {
        pattern: HirForPattern::Identifier(LocalId::new(2)),
        iterable: local(1),
        body: HirBlock::new(vec![], sp()),
        bounds_prechecks: Vec::new(),
        has_outer_continue: false,
        meta: HirLoopMeta::default(),
    }));
    let info = info_of(vec![func(vec![each])], 0);
    assert!(!info.will_return, "a loop denies the will-return proof");
    assert!(!info.must_progress);
}

/// An intrinsic is no edge, but a call inside a loop still bars `must_progress`
/// whatever it calls.
#[test]
fn test_classify_intrinsic_call_in_bounded_loop_is_not_progressing() {
    let intrinsic = node(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Builtin(BuiltinId::new(4)),
        args: vec![],
        callee_span: sp(),
        effect: Default::default(),
    }));
    let fl = counted_for(
        int_lit(10),
        incdec(0),
        vec![stmt(HirStmtKind::Expression(intrinsic))],
    );
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(!info.must_progress);
}

const DISPATCHED_TRAIT: TypeId = TypeId::new(3);
const FIRST_BOX_CLASS: u32 = 100;

fn dispatch_through_trait() -> HirStmt {
    stmt(HirStmtKind::Expression(node(HirExprKind::Call(
        HirCallExpr {
            target: HirCallTarget::TraitMethod {
                trait_id: DISPATCHED_TRAIT,
                method_index: TraitMethodIndex::new(0),
            },
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        },
    ))))
}

/// `funcs` with one dispatch row of the trait per entry of `declarers`,
/// each naming that function as its only slot; reads back function 0.
fn info_with_rows(funcs: Vec<HirFunction>, declarers: &[u32]) -> TerminationInfo {
    let mut p = HirProgram::default();
    p.functions = funcs;
    for (class, body) in declarers.iter().enumerate() {
        p.trait_box_rows.push(TraitBoxRow {
            trait_id: DISPATCHED_TRAIT,
            value_ty: HirType::I32,
            box_class: TypeId::new(FIRST_BOX_CLASS + class as u32),
            shims: vec![FunctionId::new(*body)],
        });
    }
    compute(&mut p);
    p.termination
        .get(&FunctionId::new(0))
        .copied()
        .unwrap_or_default()
}

/// A trait call returns when every body its dispatch can run does.
#[test]
fn test_classify_trait_call_returns_when_every_declarer_does() {
    let info = info_with_rows(
        vec![
            func_id(0, vec![dispatch_through_trait()]),
            func_id(1, vec![]),
            func_id(2, vec![]),
        ],
        &[1, 2],
    );
    assert!(info.will_return);
}

/// One declarer that spins keeps the whole call from being proven.
#[test]
fn test_classify_trait_call_is_refused_when_one_declarer_spins() {
    let info = info_with_rows(
        vec![
            func_id(0, vec![dispatch_through_trait()]),
            func_id(1, vec![]),
            func_id(2, vec![spin_forever()]),
        ],
        &[1, 2],
    );
    assert!(!info.will_return);
}

/// A trait call with no dispatch row names no body, so it denies both proofs.
#[test]
fn test_classify_trait_method_call_is_opaque() {
    let dispatch = node(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::TraitMethod {
            trait_id: TypeId::new(3),
            method_index: TraitMethodIndex::new(0),
        },
        args: vec![],
        callee_span: sp(),
        effect: Default::default(),
    }));
    let info = info_of(vec![func(vec![stmt(HirStmtKind::Expression(dispatch))])], 0);
    assert!(!info.will_return);
    assert!(!info.must_progress);
}

/// A limit above `i8::MAX`, the type of the induction in the wrap fixture.
const NARROW_LIMIT_OVERFLOW: i128 = 1000;

/// `for (let i: i8 = 0; (i as i64) < 1000; i++)`: the header compares in `i64`,
/// so the limit is one the `i8` induction never reaches — it wraps at 127 and
/// the loop spins. The comparison must be in the induction's own type.
#[test]
fn test_classify_counted_for_compared_wider_than_its_induction_is_not_progressing() {
    let narrow_induction = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I8,
        HirExprKind::Local(LocalId::new(0)),
    );
    let mut fl = counted_for(int_lit(NARROW_LIMIT_OVERFLOW), incdec(0), vec![]);
    fl.condition = Some(node(HirExprKind::CmpBinary(HirCmpBinary {
        op: CmpOp::Less,
        lhs: Box::new(narrow_induction),
        rhs: Box::new(int_lit(NARROW_LIMIT_OVERFLOW)),
        unified_ty: HirType::I64,
        signedness: ScalarSignedness::Signed,
    })));
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(
        !info.must_progress,
        "a limit compared wider than the induction may never be reached"
    );
}

/// `for (let i = 0; 10 > i; i++)` is the rising count with its test written the
/// other way round: the shared recogniser reads both spellings.
#[test]
fn test_classify_counted_for_limit_written_first_progresses() {
    let mut fl = counted_for(int_lit(10), incdec(0), vec![]);
    fl.condition = Some(cmp(CmpOp::Greater, int_lit(10), local(0)));
    let info = info_of(vec![func(vec![stmt(HirStmtKind::ForLoop(fl))])], 0);
    assert!(info.must_progress, "`10 > i` is the same test as `i < 10`");
}
