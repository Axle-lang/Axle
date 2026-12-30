//! What this scope will **not** release, filed before the walk begins.
//!
//! # Pipeline role
//!
//! Four facts about a body — which bindings it moves out, which it frees by
//! hand, which an `own ↔ Shared` transition consumes, which handle's registry
//! index it reads out as a number — plus one about its signature: every
//! parameter the caller still owns.
//!
//! Read off the source and handed straight to
//! [`axle_sema_ownership::ledger::ReleaseLedger`], which is what makes
//! withholding order-independent: a claim filed later on a withheld backing
//! comes back [`axle_sema_ownership::ledger::Claim::Withheld`], so no walker
//! needs a skip test of its own.
//!
//! # Entry / exit invariants
//!
//! Entry: the body is untouched — no cleanup has been inserted, so a release
//! naming a backing is one the *author* wrote. Exit: the ledger holds every
//! withholding with its reason and not one claim; the walk supplies those.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, LocalId};

use axle_hir::program::HirFunction;

use axle_sema_facts::ownership::released_elsewhere::ReleasedElsewhere;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use axle_sema_ownership::ledger::ReleaseLedger;

use super::release::{Backed, ReleasePlan, Withheld};
use crate::hir_passes::memory::drop_insertion::bindings::surrendered_scrutinees::SurrenderedScrutinees;

/// The locals whose release this body performs somewhere other than a scope
/// exit — or does not perform at all — each with the reason: a `free` written
/// by hand, a move into a callee, an `own ↔ Shared` transition, a handle whose
/// registry index left as a number.
///
/// Read off the source, and handed straight to the ledger: it is the ledger
/// that keeps both indexes of the fact (the storage it closes, and the name it
/// was written against), so nothing here holds a second copy that could
/// disagree with it.
pub(in super::super) fn withheld_by_name(
    f: &HirFunction,
    moved_out: &HashSet<LocalId>,
    facts: &OwnershipFacts,
    raw_index_fns: &HashSet<FunctionId>,
) -> Vec<(LocalId, Withheld)> {
    let elsewhere = ReleasedElsewhere::of_body(&f.body, facts, raw_index_fns);
    let named = |locals: HashSet<LocalId>, reason: Withheld| {
        locals.into_iter().map(move |local| (local, reason))
    };
    moved_out
        .iter()
        .map(|local| (*local, Withheld::MovedOut))
        .chain(named(
            elsewhere.freed_by_deferred_body,
            Withheld::ReleasedByHand,
        ))
        .chain(named(
            elsewhere.consumed_by_transition,
            Withheld::TransitionConsumed,
        ))
        .chain(named(elsewhere.index_escaped, Withheld::HandleIndexEscaped))
        .collect()
}

/// The ledger a function starts its walk with: empty of claims, and already
/// carrying every backing this scope will **not** release.
///
/// The four facts are collected by pre-walks, before any claim exists, and
/// withholding is order-independent — a claim filed later on a withheld
/// backing comes back [`axle_sema_ownership::ledger::Claim::Withheld`], so the
/// walk needs no skip test of its own:
///
/// * **moved out** — passed as an `own` argument, stored into an outliving
///   place, spawned. The new holder releases it;
/// * **released inside a deferred body** — a `drop local` written in a `defer` or
///   a `finally`, which runs at several exits (a `drop` anywhere else retracts
///   the release where it stands, `Walker::free_stmt`). A `close()` is not one
///   of them: it releases the resource, never the registration, which the
///   compiler owns and stamps;
/// * **index escaped** — a handle whose `rawHandle()` this body read. The
///   number it answered has a holder no name in the HIR reaches, so the scope
///   releases nothing;
/// * **consumed by a transition** — `share x` / `unshare s`
///   reclaim the operand's storage in their own lowering;
/// * **held by the caller** — every parameter whose convention is not `own`.
///   `Borrowed` and `Mutable` both read "caller retains ownership", so storage
///   reached through one is released at the call site and must not be released
///   here as well. An `own` parameter is deliberately left undeclared: this
///   scope *is* its owner, so a binding that reaches it claims the release and
///   is granted it. So is a borrowed enum its callers surrendered
///   ([`SurrenderedScrutinees`]): no caller releases it either.
pub(in super::super) fn withheld_ledger(
    f: &HirFunction,
    released: &[(LocalId, Withheld)],
) -> ReleaseLedger<Backed, ReleasePlan, Withheld> {
    let mut ledger = ReleaseLedger::new();
    // Every displacement is discarded deliberately here and below: this runs
    // *before* the walk, so no name is on the emission stack yet and there is
    // nothing a revoked filing could strand. During the walk the answer is the
    // opposite one — see `Walker::honour` (`drop_insertion::ledger::release`).
    for (local, reason) in released.iter().copied() {
        let _ = ledger.withhold(Backed::Local(local), reason);
    }
    // The caller's names, filed before any claim so the order the two facts are
    // discovered in does not matter — a `let b = xs` reached later collapses
    // onto a backing that is already spoken for.
    let surrendered = SurrenderedScrutinees::of(f);
    let callers = f
        .params
        .iter()
        .filter(|p| !p.ownership.retains_argument())
        .filter(|p| !surrendered.contains(&p.id));
    for p in callers {
        let _ = ledger.withhold(Backed::Param(p.id), Withheld::CallerOwned);
    }
    ledger
}
