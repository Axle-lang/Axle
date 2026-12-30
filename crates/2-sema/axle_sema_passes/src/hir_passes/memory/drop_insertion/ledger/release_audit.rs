//! What the release ledger left open when a body's walk ended.
//!
//! # Why this exists
//!
//! The ledger bounds a backing at **at most one** release by construction —
//! `claim` refuses a second filing — so a double free needs no check anywhere.
//! The other direction is not like that: storage this body acquired and **no**
//! producer released is a property of the *walk*, and a walk that ends without
//! asking has exactly the shape of a walk that found nothing to release. That
//! is the state a leak lives in, and the kernel answers it with
//! [`axle_sema_ownership::close::Closed`].
//!
//! # What is refused, and what is only reported
//!
//! The two readings of the residue are not the same kind of fact. Storage this
//! body **acquired** and nobody released or handed over is a producer that
//! forgot to decide: every shape that releases elsewhere files a `withhold`, so
//! what is left has no owner at all. That is refused ([`unreleased`]), as an
//! internal error, because the alternative is a leak no exit code shows.
//! Storage nobody **vouched for** is the safe direction — a claim refused for
//! want of an origin — and is told, not refused.
//!
//! # One verdict, two readers
//!
//! A verdict that releases nothing is derived once and handed to the decision
//! journal and, under `AXLE_OWNERSHIP_AUDIT`, to stderr. A build with neither
//! pays a thread-local read and a relaxed atomic load per body.
//!
//! # Entry / exit invariants
//!
//! Entry: one body's walk has ended and its ledger is closed. Exit: an error
//! for a body that acquired storage nobody decided about; one journal line per
//! verdict that releases nothing while a recorder is live, the same on stderr
//! when the audit is on, and nothing otherwise.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fmt::{self, Display};
use std::sync::atomic::{AtomicU8, Ordering};

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::naming;

use axle_hir::program::{HirFunction, HirTypeDef};

use axle_sema_decisions::{recording, Blocker, Outcome};
use axle_sema_ownership::close::Closed;
use axle_sema_ownership::decide::FieldOwner;

use super::release::Backed;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::decision::journal::{
    leak_blocker, note_local_release, note_name_release, ReleaseSite,
};
use crate::hir_passes::memory::drop_insertion::decision::table::SiteDecisions;
use crate::hir_passes::memory::drop_insertion::decision::{FieldDecisions, FieldSite};

/// The switch. `AXLE_OWNERSHIP_AUDIT` (any value) turns the report on.
const AUDIT_ENV: &str = "AXLE_OWNERSHIP_AUDIT";

/// `0` off, `1` on, `2` not-yet-probed — cached so the env lookup happens once.
static STATE: AtomicU8 = AtomicU8::new(2);

pub(in super::super) fn enabled() -> bool {
    match STATE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => {
            let on = env::var_os(AUDIT_ENV).is_some();
            STATE.store(on as u8, Ordering::Relaxed);
            on
        }
    }
}

/// The refusal a body earns when its walk closed with storage it acquired and
/// no producer released or handed over, `None` when every acquisition was
/// decided.
pub(in super::super) fn unreleased(
    f: &HirFunction,
    closed: &Closed<Backed>,
) -> Option<SemanticError> {
    match closed.acquired().len() {
        0 => None,
        count => Some(SemanticError::drop_insertion_unreleased_storage(
            &f.name, count, f.span,
        )),
    }
}

/// `true` when a verdict has a reader: the audit's stderr or a live journal.
fn observed() -> bool {
    enabled() || recording()
}

/// The one rendering of a verdict that releases nothing: a journal line, and
/// the same words on stderr when the audit is on.
fn publish(scope: &str, at: ReleaseSite, blocker: Blocker, what: impl Display) {
    if enabled() {
        eprintln!("[own] `{scope}` {what}");
    }
    note_name_release(at, Outcome::Declined(blocker), what);
}

/// Report what one body's walk left open, naming the body and the storage.
///
/// `acquired` is storage this body obtained and nobody released — the leak by
/// omission, already refused by [`unreleased`]. `unproven` is storage no
/// producer vouched for, where every claim was refused for want of an origin;
/// it is the safe direction, and it is journalled per name because it is what
/// a claim refused at the release door amounts to.
pub(in super::super) fn report(f: &HirFunction, closed: Closed<Backed>) {
    if closed.is_empty() || !observed() {
        return;
    }
    for backed in closed.unproven() {
        note_unvouched(f, backed);
    }
    if !enabled() {
        return;
    }
    eprintln!(
        "[own] `{}` closes with {} acquired, {} unproven; acquired={:?} unproven={:?}",
        f.name,
        closed.acquired().len(),
        closed.unproven().len(),
        closed.acquired(),
        closed.unproven(),
    );
}

/// Journal that the local `backed` names, if it is one, holds storage of
/// unstated origin.
fn note_unvouched(f: &HirFunction, backed: &Backed) {
    let local = match backed {
        Backed::Local(local) => *local,
        Backed::Param(_) | Backed::Field(..) => return,
    };
    let declined = Outcome::Declined(Blocker::StorageOriginUnstated);
    note_local_release(
        f,
        local,
        declined,
        "holds storage nothing says this body obtained",
    );
}

/// Journal each array of `arrays` whose release leaves what its slots hold, in the
/// order the body declares them.
///
/// The buffer an array literal fills hands its slots to the array it initialises,
/// which answers for them.
pub(in super::super) fn report_slots_left(f: &HirFunction, arrays: &HashSet<LocalId>) {
    if arrays.is_empty() || !recording() {
        return;
    }
    let left = f.locals.iter().filter(|local| arrays.contains(&local.id));
    for declared in left.filter(|local| !naming::is_internal(&local.name)) {
        note_local_release(
            f,
            declared.id,
            Outcome::Declined(Blocker::SlotMayHaveAnotherOwner),
            "leaves what its slots hold",
        );
    }
}

/// Report each site of one body whose decision is a refusal or a declared
/// leak, with the verdict and where the site is.
///
/// `owed` holds the sites of the body that owe a verdict. A store into a scalar
/// is filed too and displaces nothing to release, so it is no leak to tell.
///
/// One line per site, so the list of declared leaks is the list a reader of a
/// whole program counts and sorts by reason.
pub(in super::super) fn report_decisions(
    f: &HirFunction,
    decisions: &SiteDecisions,
    owed: &HashMap<HirNodeId, Span>,
) {
    if !observed() {
        return;
    }
    for left in decisions.unanswered() {
        let Some(span) = owed.get(&left.site) else {
            continue;
        };
        let cause = decisions
            .cause(left.site)
            .map_or_else(String::new, |why| format!(" ({why:?})"));
        let node = ReleaseSite::Node {
            function: f.id,
            node: left.site,
        };
        publish(
            &f.name,
            node,
            left.blocker,
            format_args!(
                "leaves the site at {span} in {:?}: {:?}{cause}",
                span.source(),
                left.owner
            ),
        );
    }
}

/// Report the field verdicts of `scope` that are declared leaks, and the
/// fields owed a release that got no verdict.
///
/// An owed field with no verdict is memory safe — the field leaks — but it is
/// a release the walk was owed and did not file, so it is told apart.
pub(in super::super) fn report_field_decisions(
    scope: &str,
    at: ReleaseSite,
    decisions: &FieldDecisions,
    unfiled: &[FieldSite],
    types: &[(TypeId, HirTypeDef)],
) {
    if !observed() {
        return;
    }
    for (site, owner) in decisions.declared_leaks() {
        let reason = match owner {
            FieldOwner::Leaked { reason } => reason,
            FieldOwner::Released => continue,
        };
        let field = FieldName::of(types, site);
        publish(
            scope,
            at,
            leak_blocker(reason),
            format_args!("leaves `{field}`: {owner:?}"),
        );
    }
    for site in unfiled {
        let field = FieldName::of(types, site);
        publish(
            scope,
            at,
            Blocker::FieldReleaseNotFiled,
            format_args!("owes `{field}` a release and filed none"),
        );
    }
}

/// What the audit calls a field: its holder's name and its own.
struct FieldName<'a> {
    holder: &'a str,
    field: &'a str,
}

impl<'a> FieldName<'a> {
    /// The names `types` declares for `site`, or a placeholder for an index
    /// the holder does not declare.
    fn of(types: &'a [(TypeId, HirTypeDef)], site: &FieldSite) -> Self {
        let Some((_, def)) = types.get(site.holder.index()) else {
            return FieldName {
                holder: UNNAMED,
                field: UNNAMED,
            };
        };
        let field = def
            .declared_fields()
            .get(site.field.index())
            .map_or(UNNAMED, |field| field.name.as_str());
        FieldName {
            holder: def.name(),
            field,
        }
    }
}

impl fmt::Display for FieldName<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.holder, self.field)
    }
}

/// What the audit prints for a name the program does not declare.
const UNNAMED: &str = "<undeclared>";

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::LocalId;

    use axle_sema_ownership::ledger::{Origin, ReleaseLedger};

    use super::*;
    use crate::hir_passes::memory::drop_insertion::ledger::release::{ReleasePlan, Withheld};

    type Ledger = ReleaseLedger<Backed, ReleasePlan, Withheld>;

    const BUFFER: Backed = Backed::Local(LocalId::new(0));

    /// A ledger whose one local was allocated by this body.
    fn ledger_with_an_acquisition() -> Ledger {
        let mut ledger = Ledger::new();
        ledger.originate(BUFFER, Origin::Acquired);
        ledger
    }

    #[test]
    fn test_unreleased_refuses_an_acquisition_nobody_decided_about() {
        let closed = ledger_with_an_acquisition().close();
        let refusal = unreleased(&HirFunction::default(), &closed);
        assert!(refusal.is_some(), "an acquired backing was left open");
    }

    #[test]
    fn test_unreleased_accepts_an_acquisition_with_a_filed_release() {
        let mut ledger = ledger_with_an_acquisition();
        assert!(ledger.claim(BUFFER, ReleasePlan::ByType).is_granted());
        let closed = ledger.close();
        assert!(unreleased(&HirFunction::default(), &closed).is_none());
    }

    /// Storage nobody vouched for is the safe direction: no release was
    /// granted, so there is nothing a producer forgot.
    #[test]
    fn test_unreleased_accepts_storage_nobody_vouched_for() {
        let mut ledger = Ledger::new();
        ledger.declare(BUFFER);
        assert!(!ledger.claim(BUFFER, ReleasePlan::ByType).is_granted());
        let closed = ledger.close();
        assert!(
            !closed.unproven().is_empty(),
            "the fixture left it unproven"
        );
        assert!(unreleased(&HirFunction::default(), &closed).is_none());
    }
}
