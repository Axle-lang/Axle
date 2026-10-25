//! The driver: decide one function's fate, then rewrite its body.
//!
//! Entry invariant: the HIR is post-`drop_insertion` and post-inline; the exit
//! invariant is the module's. A function the gates refuse is left
//! byte-identical.

use std::collections::HashMap;
use std::mem;

use axle_ast::Mutability;
use axle_diagnostics::{Span, SyntheticReason};
use axle_hir::decision::{recording, Outcome};
use axle_hir::{
    FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind, HirType,
    HirVariableDecl, HirWhileStmt, LocalId, NodeIdAllocator, ParamId, Reason,
};

use crate::hir_passes::{self, LocalMinter};

use super::eligibility::{calls_itself, is_eligible, single_tail_value};
use super::journal::{refusal, verdict};
use super::rewrite::{is_tail_self, Tre};

pub(super) fn try_rewrite_function(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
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
    let tail_calls = TailSelfCalls { self_id, arity };
    if !is_eligible(f) || tail_calls.in_block(&f.body) == 0 {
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

/// Rewrite a body whose tail *value* is a direct self-tail call carried in
/// `body.result` into the equivalent trailing `return <call>;`. A
/// function-body block's tail value IS its return value, so the move is
/// semantics-preserving.
///
/// Soundness w.r.t. owned-local cleanup: `drop_insertion` runs before this
/// pass and, when a scope-exit drop must run *after* the tail value, has
/// already hoisted that value into a temp (`walk::return_exit` /
/// `walk::block_tail::hoist_result_past_decs`). So if the tail is *still* a bare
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
/// (never `Span::dummy` in production). Re-exported for [`super::rewrite`].
pub(super) fn synth(from: Span) -> Span {
    Span::Inherited {
        from: from.primary(),
        reason: SyntheticReason::TailCallElim,
    }
}

/// The self-calls one function's rewrite can turn into a loop: those returned
/// directly from a top-level statement or an `if` branch (the rewrite's own
/// descent).
struct TailSelfCalls {
    self_id: FunctionId,
    arity: usize,
}

impl TailSelfCalls {
    fn in_block(&self, block: &HirBlock) -> usize {
        block.stmts.iter().map(|s| self.in_stmt(s)).sum()
    }

    fn in_stmt(&self, stmt: &HirStmt) -> usize {
        match &stmt.kind {
            HirStmtKind::Return(Some(e)) if is_tail_self(e, self.self_id, self.arity) => 1,
            HirStmtKind::If(ifs) => {
                let then = self.in_block(&ifs.then_block);
                let els = ifs.else_block().map_or(0, |b| self.in_block(b));
                let chain = ifs.else_if().map_or(0, |s| self.in_stmt(s));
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
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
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
}
