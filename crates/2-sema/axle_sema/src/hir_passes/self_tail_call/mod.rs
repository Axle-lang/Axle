//! Self-tail-recursion → loop (TRE).
//!
//! Pipeline role: a `run_post_check` transform that turns a directly
//! self-recursive **tail** call into an in-place loop, so a recursion
//! that is O(depth) in stack frames becomes O(1) — the canonical
//! accumulator shape `fn fact(n, acc) { if (n<=1) return acc; return
//! fact(n-1, acc*n); }` stops overflowing the stack and runs as a plain
//! counted loop.
//!
//! Entry invariant: the HIR is post-blocking-checks and post-inline. Exit
//! invariant: every eligible function reads its parameters through
//! mutable shadow locals seeded once at entry, its body is wrapped in a
//! `while(true)`, and each rewritable tail self-return has become a
//! simultaneous parameter update + `continue`.
//!
//! ## Eligibility (all required)
//! - kind is `Free` or `StaticMethod` — no implicit `self` to re-bind;
//! - the body has no tail-expression result (`block.result == None`) —
//!   established by a normalisation step first: a body whose return value is
//!   a *final expression* (`{ …; f(n-1) }`, no explicit `return`) has that
//!   `body.result` self-tail call moved into a trailing `return <call>;`
//!   (see [`single_tail_value`] / [`normalize_self_tail_result`]), so the
//!   final-expression and explicit-`return` spellings are optimised alike;
//! - **every parameter is shadowable** (`is_tre_shadowable`) — the shadow
//!   locals are reassigned each iteration, so a parameter qualifies only
//!   when that reassignment is a bare value copy with no ownership /
//!   refcount machinery to re-run. By-value scalars qualify because they
//!   carry none; every **non-owning** parameter qualifies because the
//!   callee never had to release it, so copying its pointer is all the
//!   reassignment does. An `own` parameter does not: the callee is
//!   responsible for the referent, and silently overwriting the shadow
//!   would leak it;
//! - the body provably terminates on every path (so the `while(true)`
//!   can only be left by a `return`, never by falling through);
//! - at least one **rewritable** tail self-return exists.
//!
//! A tail self-return is rewritable only at the function's top level or
//! inside `if` branches — never inside an inner loop (its `continue`
//! would target that loop) nor inside `try` / `synchronized` / `defer`
//! (turning the `return` into `continue` would skip finalisation). Those
//! sites, and every non-tail self-call, are left as ordinary recursive
//! calls — correct, just not loop-optimised.
//!
//! ## Owned body locals
//!
//! Eligibility constrains only the **parameters**; the body may still
//! declare owned heap locals (`let b = new Thing()`, a
//! `malloc<T>` array). Their lifetimes stay correct because
//! `drop_insertion` (a blocking-check transform that runs *before* this
//! pass) has already stamped the explicit scope-exit drop
//! (`DropOwnedObject` / `StackDtor` / `DropArray`) ahead of the tail
//! `return`. The rewrite re-emits those drops verbatim (they fall through
//! the enumerated pass-through arm) and only turns the `Return` into the
//! continue-sequence, so each drop still runs before the `continue` and
//! the next iteration re-initialises the local — no leak, no double-free.
//! Locked by `compile_pass/optimize/tre_owned_body_local.axle`.
//!
//! ## Non-terminating input
//!
//! A recursion with no base case (`fn loop(n) { return loop(n+1); }`)
//! still satisfies `block_terminates` (every leaf is a `return`) and is
//! eligible. Both the original and the rewrite are non-terminating, so
//! the "does it stop" semantics is preserved — but the *manifestation*
//! changes: the original overflows the stack (`SIGSEGV` / abort, an
//! observable abnormal exit), while the `while(true)` rewrite no leaf can
//! leave spins forever (a hang). This is the intended effect of TRE
//! (the whole point is to stop overflowing the stack); a reader seeing a
//! hang on an already-broken program should not mistake it for a
//! regression this pass introduced.

mod rewrite;

use std::collections::HashMap;
use std::mem;

use axle_ast::Mutability;
use axle_diagnostics::{Span, SyntheticReason};
use axle_hir::decision::{record, recording, Blocker, Decision, Outcome, Subject};
use axle_hir::{
    control_flow, FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction,
    HirFunctionKind, HirProgram, HirStmt, HirStmtKind, HirType, HirVariableDecl, HirWhileStmt,
    LocalId, NodeIdAllocator, ParamId, Reason,
};

use crate::hir_passes::{self, LocalMinter};
use rewrite::{is_tail_self, Tre};

/// Rewrite every eligible self-tail-recursive function into a loop.
pub(super) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        try_rewrite_function(f, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

/// File this function's tail-recursion verdict.
///
/// Only functions that **call themselves** are filed. Every other function in
/// the program would otherwise report a refusal, and the answer to "why is my
/// recursion not a loop" would arrive buried under every function that never
/// asked the question.
fn verdict(f: &HirFunction, outcome: Outcome, detail: String) {
    let (id, name) = (f.id, f.name.clone());
    record(move || Decision {
        pass: "self_tail_call",
        function: Some(id),
        node: None,
        subject: Subject::TailCall,
        outcome,
        detail: format!("`{name}`: {detail}"),
    });
}

/// Why this function was left alone, when it calls itself and was not rewritten.
///
/// Each arm names the premise the rewrite needed, in the order
/// [`is_eligible`] checks them, so the answer is the *first* thing that would
/// have to change rather than a list of everything wrong at once.
fn refusal(f: &HirFunction) -> (Blocker, String) {
    if f.is_async {
        return (
            Blocker::BodyNotAnalysable,
            "an async body suspends, so its frame outlives the call".to_string(),
        );
    }
    if !matches!(
        f.kind,
        HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. }
    ) {
        return (
            Blocker::BodyNotAnalysable,
            "only a free or static function is rewritten; a receiver is not a shadowable parameter"
                .to_string(),
        );
    }
    if let Some(p) = f.params.iter().find(|p| !is_tre_shadowable(p)) {
        return (
            Blocker::ParameterOwnsItsArgument,
            format!("parameter `{}` takes ownership of its argument", p.name),
        );
    }
    if !control_flow::block_terminates(&f.body, true) {
        return (
            Blocker::NotEveryPathReturns,
            "a path out of the body falls through, and a `while(true)` is left only by a `return`"
                .to_string(),
        );
    }
    (
        Blocker::RecursionNotInTailPosition,
        "the self-call is not the whole of what the function returns".to_string(),
    )
}

fn try_rewrite_function(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
    let self_id = f.id;
    let arity = f.params.len();
    // A body whose return value is a final expression (`{ …; f(n-1) }`, no
    // explicit `return`) carries that value in `body.result`. Move a
    // `result`-carried self-tail call into a trailing `return` so the rewrite
    // — which drives off `Return` statements — can loop it.
    normalize_self_tail_result(f, self_id, arity);
    // Whether the question was even posed. A function that never calls itself
    // has no tail recursion to fail at, and filing that would be noise.
    let recursive = recording() && calls_itself(&f.body, self_id);
    if !is_eligible(f) || count_rewritable(&f.body, self_id, arity) == 0 {
        if recursive {
            let (blocker, detail) = refusal(f);
            verdict(f, Outcome::Declined(blocker), detail);
        }
        return;
    }
    if recursive {
        verdict(
            f,
            Outcome::Applied(Reason::EveryTailCallRewritable),
            "every self-call is in tail position and every parameter is shadowable".to_string(),
        );
    }
    transform(f, ids, self_id, arity);
}

/// Whether `block` calls `self_id` anywhere at all — in tail position or not.
///
/// The opportunity predicate, and deliberately looser than the rewrite's own:
/// a self-call buried in the middle of the body is exactly the case a reader
/// wants explained, so it must reach the journal even though it is refused.
fn calls_itself(block: &axle_hir::HirBlock, self_id: FunctionId) -> bool {
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

    struct Scan {
        want: FunctionId,
        found: bool,
    }
    impl HirVisit for Scan {
        fn visit_expr(&mut self, e: &axle_hir::HirExpr) {
            if let HirExprKind::Call(c) = &e.kind {
                if matches!(c.target, HirCallTarget::Function(id) if id == self.want) {
                    self.found = true;
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut scan = Scan {
        want: self_id,
        found: false,
    };
    walk_hir_block(&mut scan, block);
    scan.found
}

/// The single value a block yields in tail position: its `result` tail
/// expression when the return value is a final expression (`{ …; f(n-1) }`),
/// otherwise the value of a lone trailing `Return(Some(_))`. `None` for an
/// empty block or a non-tail shape.
///
/// This names the tail value identically whether the source spelled an
/// explicit `return <expr>;` or left `<expr>` as the block's final
/// expression, so the driver treats the two spellings the same.
fn single_tail_value(block: &HirBlock) -> Option<&HirExpr> {
    if let Some(result) = block.result.as_deref() {
        return Some(result);
    }
    // No tail expression: an empty block yields nothing; otherwise the block's
    // value is its trailing statement only when that is a `Return(Some(_))`.
    match block.stmts.last().map(|s| &s.kind) {
        Some(HirStmtKind::Return(Some(e))) => Some(e),
        _ => None,
    }
}

/// Rewrite a body whose tail *value* is a direct self-tail call carried in
/// `body.result` into the equivalent trailing `return <call>;`. A
/// function-body block's tail value IS its return value, so the move is
/// semantics-preserving.
///
/// Soundness w.r.t. owned-local cleanup: `drop_insertion` runs before this
/// pass and, when a scope-exit drop must run *after* the tail value, has
/// already hoisted that value into a temp (`handle_return` /
/// `block_tail::hoist_result_past_decs`). So if the tail is *still* a bare
/// self-call here, no drop sits between it and the function exit — moving it
/// to a `Return` reorders nothing. When the tail value is not a bare
/// self-call (an explicit `Return` already, a hoisted temp, or any non-self
/// expression) this is a no-op.
fn normalize_self_tail_result(f: &mut HirFunction, self_id: FunctionId, arity: usize) {
    let is_result_self_tail = single_tail_value(&f.body)
        .is_some_and(|tail| is_tail_self(tail, self_id, arity))
        && f.body.result.is_some();
    if !is_result_self_tail {
        return;
    }
    if let Some(e) = f.body.result.take() {
        let e = *e;
        let span = synth(e.span);
        f.body
            .stmts
            .push(HirStmt::new(HirStmtKind::Return(Some(e)), span));
    }
}

/// Structural gates (see the module doc). Cheap checks first.
fn is_eligible(f: &HirFunction) -> bool {
    matches!(
        f.kind,
        HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. }
    ) && !f.is_async
        && f.body.result.is_none()
        && f.params.iter().all(is_tre_shadowable)
        && control_flow::block_terminates(&f.body, true)
}

/// `true` when a parameter can live in a mutable shadow local that the
/// loop reassigns once per iteration.
///
/// The bar is that reassigning the shadow must be a plain value copy.
/// A by-value scalar carries no ownership at all, so it always qualifies.
/// Otherwise the deciding fact is the parameter's **ownership**, not its
/// type: a class-typed parameter is spelled `HeapOwned(User(..))` whether
/// the callee borrows it or owns it, so the type alone cannot tell a
/// borrowed tree node from an owned one. `OwnershipKind::retains_argument`
/// is that fact — when it is false the callee never had to release the
/// referent, and overwriting the shadow with the next iteration's pointer
/// is exactly what the recursive call would have passed. When it is true
/// (`own`), the callee is responsible for the referent and silently
/// overwriting the shadow would leak it.
///
/// This is what turns a tail-recursive walk over a borrowed tree or list
/// — the idiomatic `fn walk(node : Tree, acc : i32)` — from O(depth)
/// stack frames into an O(1) loop.
fn is_tre_shadowable(p: &axle_hir::HirParameter) -> bool {
    p.ty.is_by_value_scalar() || !p.ownership.retains_argument()
}

/// Build the shadow locals + seed decls, then swap params, expand tail
/// returns, and wrap the body in `while(true)`.
fn transform(f: &mut HirFunction, ids: &mut NodeIdAllocator, self_id: FunctionId, arity: usize) {
    let span = synth(f.span);
    let (shadows, map, seeds) = prepare_shadows(f, ids, span);

    let seed = hir_passes::mint_seed(f);
    let (body_stmts, minter) = {
        let mut tre = Tre {
            ids,
            minter: LocalMinter::from_seed(seed),
            shadows,
            map,
        };
        tre.swap_params(&mut f.body);
        let original = mem::take(&mut f.body.stmts);
        let stmts = tre.expand_block(original, self_id, arity);
        (stmts, tre.minter)
    };
    minter.commit_to(f);

    let body_span = f.body.span;
    let cond = HirExpr::new(
        ids.fresh(),
        span,
        HirType::Bool,
        HirExprKind::BoolLiteral(true),
    );
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: cond,
            body: HirBlock::new(body_stmts, body_span),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        span,
    );

    let mut new_stmts = seeds;
    new_stmts.push(while_stmt);
    f.body.stmts = new_stmts;
}

/// Allocate one mutable shadow local per parameter, register it in
/// `f.locals`, and return the per-position shadow ids, the
/// `ParamId → shadow` map, and the `let shadow = Param(i)` seed decls.
fn prepare_shadows(
    f: &mut HirFunction,
    ids: &mut NodeIdAllocator,
    span: Span,
) -> (Vec<LocalId>, HashMap<ParamId, LocalId>, Vec<HirStmt>) {
    let mut minter = LocalMinter::for_function(f);
    let mut shadows = Vec::with_capacity(f.params.len());
    let mut map = HashMap::new();
    let mut seeds = Vec::with_capacity(f.params.len());
    for p in &f.params {
        let local = minter.fresh(|_| format!("tre.{}", p.name), p.ty.clone(), f.span);
        shadows.push(local);
        map.insert(p.id, local);
        let param = HirExpr::new(ids.fresh(), span, p.ty.clone(), HirExprKind::Param(p.id));
        seeds.push(seed_decl(local, &p.name, &p.ty, param, span));
    }
    minter.commit_to(f);
    (shadows, map, seeds)
}

fn seed_decl(local: LocalId, name: &str, ty: &HirType, init: HirExpr, span: Span) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: format!("tre.{name}"),
            ty: ty.clone(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        span,
    )
}

/// A synthesised node's span: inherits the source position it was
/// rewritten from, tagged with the tail-call-elimination provenance
/// (never `Span::dummy` in production). Shared with [`rewrite`].
pub(super) fn synth(from: Span) -> Span {
    Span::Inherited {
        from: from.primary(),
        reason: SyntheticReason::TailCallElim,
    }
}

/// Count the rewritable tail self-returns reachable through top-level
/// statements and `if` branches only (mirrors the rewrite's descent).
fn count_rewritable(block: &HirBlock, self_id: FunctionId, arity: usize) -> usize {
    block
        .stmts
        .iter()
        .map(|s| count_in_stmt(s, self_id, arity))
        .sum()
}

fn count_in_stmt(stmt: &HirStmt, self_id: FunctionId, arity: usize) -> usize {
    match &stmt.kind {
        HirStmtKind::Return(Some(e)) if is_tail_self(e, self_id, arity) => 1,
        HirStmtKind::If(ifs) => {
            let then = count_rewritable(&ifs.then_block, self_id, arity);
            let els = ifs
                .else_block()
                .map_or(0, |b| count_rewritable(b, self_id, arity));
            let chain = ifs
                .else_if()
                .map_or(0, |s| count_in_stmt(s, self_id, arity));
            then + els + chain
        }
        // Every other statement contributes nothing (a non-tail return,
        // or a self-call inside a loop / try / block). Enumerated with no
        // wildcard so a new `HirStmtKind` forces a decision here.
        HirStmtKind::Return(_)
        | HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Block(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => 0,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        decision, ArenaId, ArithOp, CmpOp, FunctionId, HirArithBinary, HirBlock, HirCallExpr,
        HirCallTarget, HirCmpBinary, HirFunction, HirIfStmt, HirNodeId, HirParameter, HirProgram,
        ParamId, ScalarSignedness, TypeId,
    };

    use super::*;

    fn param(id: u32, name: &str) -> HirParameter {
        HirParameter {
            id: ParamId::new(id),
            name: name.to_string(),
            ty: HirType::I32,
            ..HirParameter::default()
        }
    }

    fn param_ref(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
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

    /// `fn fact(n, acc) { if (n <= 1) { return acc; } return fact(n-1, acc*n); }`
    fn fact() -> HirFunction {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op: CmpOp::LessEq,
                lhs: Box::new(param_ref(0)),
                rhs: Box::new(int(1)),
                unified_ty: HirType::I32,
            }),
        );
        let base = HirStmt::new(HirStmtKind::Return(Some(param_ref(1))), Span::new(0, 1));
        let guard = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![base], Span::new(0, 1)),
                else_arm: None,
            }),
            Span::new(0, 1),
        );
        let tail = HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::I32,
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(FunctionId::new(0)),
                    args: vec![
                        arith(ArithOp::Sub, param_ref(0), int(1)),
                        arith(ArithOp::Mul, param_ref(1), param_ref(0)),
                    ],
                    callee_span: Span::new(0, 1),
                    effect: Default::default(),
                }),
            ))),
            Span::new(0, 1),
        );
        HirFunction {
            id: FunctionId::new(0),
            name: "fact".into(),
            params: vec![param(0, "n"), param(1, "acc")],
            return_type: HirType::I32,
            body: HirBlock::new(vec![guard, tail], Span::new(0, 1)),
            ..Default::default()
        }
    }

    #[test]
    fn test_tre_fact_is_rewritten_to_while_loop() {
        let mut p = HirProgram::new();
        p.push_function(fact());
        run(&mut p);
        let body = &p.functions[0].body;
        // Two seed decls (n, acc) then the while(true).
        assert_eq!(body.stmts.len(), 3, "seeds + while, got {:#?}", body.stmts);
        assert!(matches!(body.stmts[0].kind, HirStmtKind::VariableDecl(_)));
        assert!(matches!(body.stmts[1].kind, HirStmtKind::VariableDecl(_)));
        assert!(matches!(body.stmts[2].kind, HirStmtKind::While(_)));
    }

    #[test]
    fn test_tre_loop_body_ends_in_continue_no_self_call() {
        let mut p = HirProgram::new();
        p.push_function(fact());
        run(&mut p);
        let HirStmtKind::While(w) = &p.functions[0].body.stmts[2].kind else {
            panic!("expected while");
        };
        // The tail return became `let t0=…; let t1=…; s0=t0; s1=t1; continue`.
        let last = w.body.stmts.last().expect("non-empty loop body");
        assert!(matches!(last.kind, HirStmtKind::Continue));
    }

    /// An `own` parameter is the callee's to release; overwriting its
    /// shadow once per iteration would leak the referent.
    #[test]
    fn test_tre_skips_owned_pointer_params() {
        for ty in [
            HirType::String,
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::HeapShared(Box::new(HirType::I32)),
            HirType::HeapWeak(Box::new(HirType::I32)),
        ] {
            let mut f = fact();
            f.params[0].ty = ty.clone();
            f.params[0].ownership = OwnershipKind::Owned;
            let mut p = HirProgram::new();
            p.push_function(f);
            run(&mut p);
            assert!(
                matches!(
                    p.functions[0].body.stmts.last().map(|s| &s.kind),
                    Some(HirStmtKind::Return(_))
                ),
                "an owned {ty:?} must not be shadowed"
            );
        }
    }

    /// A borrowed or `mut` pointer parameter is a raw address the callee
    /// never releases, so reassigning its shadow copies a pointer and
    /// nothing else. A class-typed parameter is spelled `HeapOwned(User)`
    /// regardless of ownership, which is why the gate reads `ownership`
    /// and not the type — the borrowed tree / list walk is the shape this
    /// unlocks.
    #[test]
    fn test_tre_accepts_non_owning_pointer_params() {
        for ownership in [OwnershipKind::Borrowed, OwnershipKind::Mutable] {
            for ty in [
                HirType::HeapOwned(Box::new(HirType::I32)),
                HirType::Borrow(Box::new(HirType::I32)),
                HirType::Ptr(Some(Box::new(HirType::I32))),
                HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
            ] {
                let mut f = fact();
                f.params[0].ty = ty.clone();
                f.params[0].ownership = ownership;
                let mut p = HirProgram::new();
                p.push_function(f);
                run(&mut p);
                assert!(
                    matches!(
                        p.functions[0].body.stmts.last().map(|s| &s.kind),
                        Some(HirStmtKind::While(_))
                    ),
                    "a {ownership:?} {ty:?} carries no release and must be shadowable"
                );
            }
        }
    }

    /// `fn fact(n, acc) { if (n <= 1) { return acc; } fact(n-1, acc*n) }` —
    /// the tail value is a final expression (`body.result`), NOT an explicit
    /// `return`. The normalisation step moves it into a trailing `return`, so
    /// the self-tail recursion is still detected and rewritten into the loop.
    #[test]
    fn test_tre_tail_expression_body_is_rewritten_to_while_loop() {
        let mut f = fact();
        // Turn the trailing `return fact(n-1, acc*n);` statement into a
        // final-expression `body.result` (drop the explicit `return`).
        let tail = f.body.stmts.pop().expect("fact has a trailing return");
        let HirStmtKind::Return(Some(call)) = tail.kind else {
            panic!("fact's trailing statement is a Return(Some(_))");
        };
        f.body = HirBlock::with_result(f.body.stmts.clone(), call, f.body.span);
        assert!(
            f.body.result.is_some(),
            "fixture must have a final-expression tail"
        );

        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);

        let body = &p.functions[0].body;
        assert_eq!(
            body.stmts.len(),
            3,
            "seeds + while expected, got {:#?}",
            body.stmts
        );
        assert!(
            body.result.is_none(),
            "the tail expression must have been normalised away"
        );
        assert!(matches!(body.stmts[2].kind, HirStmtKind::While(_)));
        let HirStmtKind::While(w) = &body.stmts[2].kind else {
            panic!("expected while after seeds");
        };
        assert!(matches!(
            w.body.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::Continue)
        ));
    }

    #[test]
    fn test_tre_skips_non_self_recursive() {
        let mut f = fact();
        // Point the tail call at a different function id.
        if let HirStmtKind::Return(Some(e)) = &mut f.body.stmts[1].kind {
            if let HirExprKind::Call(c) = &mut e.kind {
                c.target = HirCallTarget::Function(FunctionId::new(99));
            }
        }
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        assert!(matches!(
            p.functions[0].body.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::Return(_))
        ));
    }

    fn self_call(arity_args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: arity_args,
                callee_span: Span::new(0, 1),
                effect: Default::default(),
            }),
        )
    }

    /// A self-tail-return nested inside a `while` loop must NOT be
    /// rewritten: its `continue` would target the inner loop, not the
    /// synthesised TRE loop, changing control flow. `count_rewritable`
    /// only descends into top-level / `if` sites, so the function has zero
    /// rewritable returns and is left untouched. Guards LOOP_MISC F6 (the
    /// central safety gate of the pass).
    #[test]
    fn test_tre_does_not_rewrite_self_call_inside_while() {
        // `fn fact(n, acc) { while (n<=1) { return fact(n-1, acc); } return acc; }`
        let inner_return = HirStmt::new(
            HirStmtKind::Return(Some(self_call(vec![
                arith(ArithOp::Sub, param_ref(0), int(1)),
                param_ref(1),
            ]))),
            Span::new(0, 1),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    Span::new(0, 1),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                body: HirBlock::new(vec![inner_return], Span::new(0, 1)),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::new(0, 1),
        );
        let base = HirStmt::new(HirStmtKind::Return(Some(param_ref(1))), Span::new(0, 1));
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "fact".into(),
            params: vec![param(0, "n"), param(1, "acc")],
            return_type: HirType::I32,
            body: HirBlock::new(vec![while_stmt, base], Span::new(0, 1)),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        // No rewritable site (the only self-call is under `while`) → the
        // body keeps its original shape: a `While` then a `Return`, with
        // no TRE seed decls prepended.
        let stmts = &p.functions[0].body.stmts;
        assert_eq!(stmts.len(), 2, "body must be unchanged, got {stmts:#?}");
        assert!(matches!(stmts[0].kind, HirStmtKind::While(_)));
        assert!(matches!(stmts[1].kind, HirStmtKind::Return(_)));
    }

    /// `fn swap(a, b) { if (a==b) return a; return swap(b, a); }` — the
    /// simultaneous update must read the *old* shadow values: the rewrite
    /// evaluates each new argument into a temp before any commit, so
    /// `a' = b; b' = a` does not clobber `a` before `b'` reads it. The loop
    /// body must contain two `VariableDecl` temps before the two shadow
    /// assigns. Guards LOOP_MISC F6 (the reason `emit_continue_seq` exists).
    #[test]
    fn test_tre_simultaneous_update_swap() {
        use axle_hir::CmpOp;
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op: CmpOp::Eq,
                lhs: Box::new(param_ref(0)),
                rhs: Box::new(param_ref(1)),
                unified_ty: HirType::I32,
            }),
        );
        let base = HirStmt::new(HirStmtKind::Return(Some(param_ref(0))), Span::new(0, 1));
        let guard = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![base], Span::new(0, 1)),
                else_arm: None,
            }),
            Span::new(0, 1),
        );
        // `return swap(b, a);` — arguments swapped.
        let tail = HirStmt::new(
            HirStmtKind::Return(Some(self_call(vec![param_ref(1), param_ref(0)]))),
            Span::new(0, 1),
        );
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "swap".into(),
            params: vec![param(0, "a"), param(1, "b")],
            return_type: HirType::I32,
            body: HirBlock::new(vec![guard, tail], Span::new(0, 1)),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        let HirStmtKind::While(w) = &p.functions[0].body.stmts[2].kind else {
            panic!("expected while after seeds");
        };
        // The tail expanded to: let t0=b; let t1=a; s0=t0; s1=t1; continue.
        // Two temp decls must precede the two shadow assigns so both reads
        // happen before any write (simultaneity).
        let decls = w
            .body
            .stmts
            .iter()
            .filter(|s| matches!(s.kind, HirStmtKind::VariableDecl(_)))
            .count();
        assert_eq!(
            decls, 2,
            "both new arguments must be staged into temps before committing"
        );
        let first_assign = w
            .body
            .stmts
            .iter()
            .position(|s| matches!(&s.kind, HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::Assign(_))));
        let last_decl = w
            .body
            .stmts
            .iter()
            .rposition(|s| matches!(s.kind, HirStmtKind::VariableDecl(_)));
        assert!(
            matches!((last_decl, first_assign), (Some(d), Some(a)) if d < a),
            "every temp decl must precede the first shadow commit"
        );
        assert!(matches!(
            w.body.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::Continue)
        ));
    }

    // ── what a reader is told ───────────────────────────────────────────────
    //
    // `Subject::TailCall` shipped with no producer at all: asking why a
    // recursion was not turned into a loop answered nothing, and nothing is
    // what a *satisfied* query looks like.

    use axle_hir::decision::{recorder, Blocker, Decision, Outcome, Subject};

    /// Run the pass over `f` under a recorder, and hand back the tail-call
    /// verdicts it filed.
    fn journal(f: HirFunction) -> Vec<Decision> {
        let mut p = HirProgram::new();
        p.push_function(f);
        let r = recorder().expect("a fresh thread is not recording");
        run(&mut p);
        r.take()
            .into_iter()
            .filter(|d| d.subject == Subject::TailCall)
            .collect()
    }

    /// A rewritten function says so, and names itself.
    #[test]
    fn test_journal_records_a_recursion_turned_into_a_loop() {
        let log = journal(fact());
        assert_eq!(log.len(), 1, "one verdict per recursive function");
        assert!(log[0].outcome.applied());
        assert!(
            log[0].detail.contains("fact"),
            "the function must be named: {:?}",
            log[0].detail
        );
    }

    /// **A function that never calls itself files nothing.** Every function in
    /// the program would otherwise report a refusal about a rewrite it never
    /// asked for.
    #[test]
    fn test_journal_is_silent_about_a_function_that_never_recurses() {
        let mut f = fact();
        if let HirStmtKind::Return(Some(e)) = &mut f.body.stmts[1].kind {
            if let HirExprKind::Call(c) = &mut e.kind {
                c.target = HirCallTarget::Function(FunctionId::new(99));
            }
        }
        assert!(journal(f).is_empty());
    }

    /// A self-call that is not in tail position is refused, and the answer says
    /// which premise is missing rather than that nothing happened.
    #[test]
    fn test_journal_names_a_recursion_that_is_not_in_tail_position() {
        let mut f = fact();
        // Wrap the tail call so the return value is computed *after* it: the
        // caller frame still has work to do, which is what makes it not a tail
        // call.
        if let HirStmtKind::Return(Some(e)) = &mut f.body.stmts[1].kind {
            let inner = e.clone();
            *e = HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::I32,
                HirExprKind::ArithBinary(HirArithBinary {
                    op: ArithOp::Add,
                    lhs: Box::new(inner),
                    rhs: Box::new(param_ref(0)),
                    unified_ty: HirType::I32,
                    signedness: Default::default(),
                    div: None,
                    exactness: Default::default(),
                }),
            );
        }
        let log = journal(f);
        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::RecursionNotInTailPosition)
        );
    }

    /// A parameter that takes ownership names itself in the answer, because
    /// that is the one word a reader would have to change.
    #[test]
    fn test_journal_names_the_parameter_that_owns_its_argument() {
        let mut f = fact();
        f.params[0].ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        f.params[0].ownership = OwnershipKind::Owned;
        let log = journal(f);
        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::ParameterOwnsItsArgument)
        );
        assert!(
            log[0].detail.contains('`'),
            "the parameter must be named: {:?}",
            log[0].detail
        );
    }

    /// Nothing is built when no one is recording.
    #[test]
    fn test_journal_costs_nothing_when_not_recording() {
        assert!(!decision::recording());
        let mut p = HirProgram::new();
        p.push_function(fact());
        run(&mut p);
    }
}
