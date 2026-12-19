//! Which classes share one representation, and so one verdict.
//!
//! A pointer typed as a base may hold any descendant, and a `Trait` slot any
//! implementer, so a count (or its absence) has to be the same for all of them:
//! the header sits before the object whatever class the slot thinks it holds.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::{SharingSite, SharingWitnessKind};

use axle_hir::program::{HirProgram, HirTypeDef};

use axle_sema_ownership::sharing::SharingLedger;

/// The ledger the walk files into: families keyed by class or trait id.
pub(super) type Ledger = SharingLedger<TypeId, SharingSite>;

/// A ledger holding every class, joined to its base, with the classes that
/// cannot carry a count forbidden one.
pub(super) fn declare_classes(program: &HirProgram) -> Ledger {
    let mut ledger = Ledger::new();
    for (id, def) in &program.types {
        let Some(facts) = def.class_facts() else {
            continue;
        };
        ledger.declare(*id);
        if let Some(base) = def.base_class() {
            ledger.unite(*id, base);
        }
        if !facts.origin.layout_is_mutable_here() {
            ledger.forbid(*id, class_wide(*id, SharingWitnessKind::FrozenLayout));
        }
    }
    ledger
}

/// Join a trait-typed slot's trait to the classes that implement it, once.
///
/// The slot may hold any of them, so they are one family. A trait slot has no
/// counted release, so the family is forbidden one.
pub(super) fn unite_trait_slot(
    program: &HirProgram,
    ledger: &mut Ledger,
    trait_id: TypeId,
    already: &mut HashSet<TypeId>,
) {
    if !already.insert(trait_id) {
        return;
    }
    ledger.declare(trait_id);
    ledger.forbid(
        trait_id,
        class_wide(trait_id, SharingWitnessKind::TraitObjectSlot),
    );
    for (id, def) in &program.types {
        if let HirTypeDef::Class { traits, .. } = def {
            if traits.contains(&trait_id) {
                ledger.unite(trait_id, *id);
            }
        }
    }
}

fn class_wide(class: TypeId, kind: SharingWitnessKind) -> SharingSite {
    SharingSite {
        function: None,
        node: None,
        kind,
        stored: class,
    }
}
