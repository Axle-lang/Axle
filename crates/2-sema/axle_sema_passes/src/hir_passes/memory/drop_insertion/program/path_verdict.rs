//! What one return path hands the caller: the judgement
//! [`returns_fresh`](super::returns_fresh) folds over every `return` of a body,
//! under the callee verdicts of the current round.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ResultAlias;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirMatch};
use axle_hir::pattern::HirPattern;

use axle_sema_facts::ownership::reclaim::{is_fresh_owned_alloc_with, FreshTemps};

use crate::hir_passes::memory::drop_insertion::bindings::parked_locals::ParkedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::{
    LiteralSources, SoleUseTemps,
};
use crate::hir_passes::memory::drop_insertion::bindings::transferred::Transferred;

use super::callee_returns::CalleeReturns;
use super::returns_fresh::ReturnedStorage;

/// What the path analysis reads: the callee verdicts so far, the names the
/// caller transferred in, the slots the body writes after binding them, and
/// the locals found to hold a proven value.
pub(super) struct PathCtx<'a> {
    pub(super) callees: CalleeReturns<'a>,
    /// The `string` temps a returned struct literal may take a buffer over
    /// from ([`SoleUseTemps`]).
    pub(super) temps: &'a SoleUseTemps<'a>,
    pub(super) transferred: &'a Transferred,
    pub(super) written: &'a HashSet<LocalId>,
    /// The locals and parameters the body hands to a second owner: one of them
    /// is not the caller's alone however it was declared or transferred in.
    pub(super) parked: &'a ParkedLocals,
    /// The payload binders `payload_binder_move` stamped
    /// ([`axle_hir::program::HirLocal::binder_owns_payload`]): their union slot is
    /// cleared for the arm, so a returned binder hands the payload out instead
    /// of aliasing what the local enum still releases.
    pub(super) payload_binders: &'a HashSet<LocalId>,
    /// The scalar buffers a returned struct literal carries out: declared from a
    /// new buffer, named by one field of that literal and otherwise only
    /// indexed, measured or lent (`IndexOnlyLocals::lending_and_carried_out`).
    pub(super) carried_out: &'a HashSet<LocalId>,
    /// The verdict of the value each local was declared from.
    pub(super) fresh_locals: HashMap<LocalId, ReturnedStorage>,
}

impl PathCtx<'_> {
    /// What this body knows when it asks whether a returned struct literal
    /// takes a value over.
    fn literal_sources(&self) -> LiteralSources<'_> {
        LiteralSources {
            temps: self.temps,
            callees: self.callees,
        }
    }

    /// What a return path asks a struct literal with: the sources every reader
    /// shares, and the buffers the returned literal carries out.
    ///
    /// A carried-out buffer appears in no literal but the one a `return` hands
    /// back, so the other readers of `path_storage` (a `let`, a store, an
    /// argument) never meet one: the `let` that names it is a second name, and
    /// leaves it out of the set.
    fn return_sources(&self) -> ReturnSources<'_> {
        ReturnSources {
            shared: self.literal_sources(),
            carried_out: self.carried_out,
        }
    }
}

/// The [`FreshTemps`] of a return path: [`LiteralSources`], and the buffers a
/// returned literal carries out, whose own release the exit withholds because
/// the literal names them, so the caller's release of the value is the one.
struct ReturnSources<'a> {
    shared: LiteralSources<'a>,
    carried_out: &'a HashSet<LocalId>,
}

impl FreshTemps for ReturnSources<'_> {
    fn is_sole_use_fresh(&self, local: u32) -> bool {
        self.shared.is_sole_use_fresh(local) || self.carried_out.contains(&LocalId::new(local))
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.shared.owns_nothing(ty)
    }

    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        self.shared.call_hands_over(target)
    }
}

/// What one return path yields: an allocation made here
/// ([`FreshAlloc`](ReturnedStorage::FreshAlloc)), storage the caller transferred
/// in or a callee proven to hand it over ([`SoleOwner`](ReturnedStorage::SoleOwner)
/// at least), or nothing proven.
///
/// The reassignment guard is load-bearing for soundness: a local reassigned
/// after its `let`-init (`let m = new T(); …; m = other; return m;`) no longer
/// provably holds the fresh allocation its declaration records — `other` may
/// be an aliased parameter / borrow the caller still owns. Trusting the stale
/// declaration would stamp the function fresh, and drop-insertion would free
/// the caller's `let x = f()` binding at scope exit → a double-free. Treating
/// a reassigned local as unproven keeps the failure on the safe side (a leak).
/// The one exception is a local every write of which is a plain store of a
/// proven value ([`FreshLocals`](super::fresh_locals::FreshLocals)): it holds
/// a proven value at every `return`.
/// The same guard covers the transferred names ([`Transferred`]), with no
/// exception.
pub(super) fn path_storage(e: &HirExpr, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let leaf = e.peel_transparent();
    if is_fresh_owned_alloc_with(leaf, &ctx.return_sources()) {
        return ReturnedStorage::FreshAlloc;
    }
    match &leaf.kind {
        HirExprKind::EnumCtor { .. }
        | HirExprKind::Downgrade(_)
        | HirExprKind::TryUnwrapShared(_) => ReturnedStorage::FreshAlloc,
        // A `null` hands the caller nothing to release, and nothing an operand
        // or a field still names: the other paths decide the verdict.
        HirExprKind::NullLiteral => ReturnedStorage::FreshAlloc,
        HirExprKind::Local(id) => {
            if let Some(v) = ctx.fresh_locals.get(id) {
                *v
            } else if ctx.transferred.locals.contains(id) && !ctx.parked.contains(*id) {
                ReturnedStorage::SoleOwner
            } else {
                ReturnedStorage::Unproven
            }
        }
        HirExprKind::Param(id)
            if ctx.transferred.params.contains(id) && !ctx.parked.contains_param(*id) =>
        {
            ReturnedStorage::SoleOwner
        }
        HirExprKind::Call(_) | HirExprKind::Await(_) => leaf
            .produced_by_call()
            .map_or(ReturnedStorage::Unproven, |result| {
                call_storage(result.call, ctx)
            }),
        HirExprKind::Match(m) => match_storage(m, ctx),
        _ => ReturnedStorage::Unproven,
    }
}

/// What a call hands back: the callee's own verdict, or, for a callee whose
/// result is one of its arguments (`return self`), what that argument is
/// here. A fresh local handed through `me()` is still this body's alone; the
/// pointer existed before the call, so the verdict is at most `SoleOwner`.
fn call_storage(call: &HirCallExpr, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let verdict = ctx.callees.verdict(&call.target);
    if verdict.caller_solely_owns() {
        return verdict;
    }
    let ResultAlias::Input { index } = ctx.callees.facts.result_alias(&call.target) else {
        return verdict;
    };
    match call
        .args
        .get(index)
        .map(|argument| path_storage(argument, ctx))
    {
        Some(handed) if handed.caller_solely_owns() => ReturnedStorage::SoleOwner,
        _ => verdict,
    }
}

/// What a `match` hands back.
///
/// Over a **parameter** scrutinee, an arm whose value is one of its own payload
/// binders hands that payload out of the enum. The callee never owned the
/// parameter, and `store_away` records such a parameter at the `Sole` rung, so
/// the caller has surrendered the enum and the value is the caller's to free.
/// Every other arm is judged as its own expression, so a fresh allocation stays
/// fresh and an unproven value keeps the whole match unproven.
///
/// A **local** scrutinee is proven only when the yielding binder is stamped
/// ([`axle_hir::program::HirLocal::binder_owns_payload`]): the stamp cleared the union
/// slot, so the local's scope-exit teardown does not release the payload and
/// the value handed back has one owner — the caller. `SoleOwner` rather than
/// `FreshAlloc`, because the enum may itself have arrived from a callee, which
/// forbids the `noalias` promise.
fn match_storage(m: &HirMatch, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let scrutinee = m.scrutinee.peel_transparent();
    let over_parameter = matches!(
        &scrutinee.kind,
        HirExprKind::Param(_) | HirExprKind::SelfExpr
    );
    let over_local = matches!(&scrutinee.kind, HirExprKind::Local(_));
    if !over_parameter && !over_local {
        return ReturnedStorage::Unproven;
    }
    let mut verdict = ReturnedStorage::FreshAlloc;
    for arm in &m.arms {
        let HirPattern::EnumVariant { bindings, .. } = &arm.pattern else {
            return ReturnedStorage::Unproven;
        };
        let body = arm.body.peel_transparent();
        let yields_binder = match &body.kind {
            HirExprKind::Local(local) => {
                bindings.iter().any(|(_, binder)| binder == local)
                    && (over_parameter || ctx.payload_binders.contains(local))
            }
            _ => false,
        };
        let handed_out = if yields_binder {
            ReturnedStorage::SoleOwner
        } else {
            path_storage(body, ctx)
        };
        verdict = verdict.meet(handed_out);
    }
    verdict
}
