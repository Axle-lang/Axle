//! Writing the verdict down: on the class, on the program, and in the journal.

use std::collections::BTreeSet;

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::{ClassSharing, HirProgram, SharingSite, SharingWitness, SharingWitnessKind, TypeId};

use axle_sema_kernel::ownership::{Arity, Sharing};

/// The label every decision of this pass is filed under: the schedule's.
const PASS: &str = "object-sharing";

/// Stamp every class's verdict, the sites behind them, and one journal entry per
/// site that kept a class from being sole.
pub(super) fn stamp(program: &mut HirProgram, sharing: &Sharing<TypeId, SharingSite>) {
    let classes: Vec<TypeId> = program
        .types
        .iter()
        .filter(|(_, def)| def.class_facts().is_some())
        .map(|(id, _)| *id)
        .collect();
    let mut witnesses = Vec::new();
    let mut sites = BTreeSet::new();
    for class in classes {
        let arity = sharing.arity(&class);
        let verdict = match arity {
            Arity::Sole => ClassSharing::Sole,
            Arity::Counted => ClassSharing::Counted,
            Arity::Unrepresentable => ClassSharing::Unrepresentable,
        };
        if let Some(facts) = program
            .types_def_mut(class)
            .and_then(|def| def.class_facts_mut())
        {
            facts.set_sharing(verdict);
        }
        if arity == Arity::Sole {
            continue;
        }
        let reasons = sharing
            .reasons_to_count(&class)
            .iter()
            .chain(sharing.obstacles(&class));
        for site in reasons {
            witnesses.push(SharingWitness { class, site: *site });
            sites.insert(*site);
        }
    }
    program.set_sharing_witnesses(witnesses);
    for site in sites {
        file_decision(program, site);
    }
}

fn file_decision(program: &HirProgram, site: SharingSite) {
    let blocker = match site.kind {
        SharingWitnessKind::FieldStore
        | SharingWitnessKind::ElementStore
        | SharingWitnessKind::UnprovenCallResult
        | SharingWitnessKind::UnprovenValue => Blocker::StoreNotProvenUnique,
        SharingWitnessKind::FrozenLayout => Blocker::ClassLayoutIsFrozen,
        SharingWitnessKind::TraitObjectSlot => Blocker::TraitObjectHasNoCountedRelease,
    };
    record(|| Decision {
        pass: PASS,
        function: site.function,
        node: site.node,
        subject: Subject::ObjectSharing,
        outcome: Outcome::Declined(blocker),
        detail: format!(
            "`{}` has more than one holder here",
            program.type_def(site.stored).name()
        ),
    });
}
