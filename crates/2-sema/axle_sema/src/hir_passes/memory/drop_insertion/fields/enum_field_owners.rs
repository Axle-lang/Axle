//! Which fields hold an enum whose payload their holder alone owns.
//!
//! Pipeline role: asked by the destructor synthesiser before any destructor
//! exists, so that the teardown set and the destructor bodies admit an enum field
//! under the same proof that lets a store release the value it displaces. Entry:
//! a lowered program and its ownership facts. Exit: the `(holder, field index)`
//! pairs [`FieldPlan`] proves single-owner whose release is the enum payload
//! teardown.
//!
//! # Why the type cannot answer
//!
//! An enum is an inline value, so reading it out of a field copies the payload
//! pointers it carries, and no pass tracks such a copy as an owner. A holder that
//! released the payload at teardown while a copy still read it would free storage
//! under a live name. The field plan already answers that question for every
//! other single-owner field — never read into a binding, returned, passed on or
//! stored elsewhere, and every store moving in a unique owner — so the enum field
//! is held to the same rule rather than to a second one.
//!
//! # Which way it errs
//!
//! A field the plan refuses keeps its payload unreleased: a leak, measurable and
//! memory-safe. The proof is taken before the destructors exist, and the claim it
//! admits is recorded on the program (`HirProgram::ownership_proofs.released_enum_fields`). The
//! field-store reclaim solves the plan again after the transforms, and
//! `drop_insertion` refuses the program when that second solve finds a second
//! holder for a field the claim lists: the two answers cannot drift apart
//! unseen.

use std::collections::HashSet;

use axle_hir::{HirProgram, HirType, TypeId};

use axle_hir_facts::ownership::reclaim::CleanMoveIns;
use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::field_plan::{FieldPlan, FieldPlanInputs};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::TraitDispatch;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh;

/// The enum fields whose payload the holder alone owns, keyed by `(holder,
/// flattened field index)`.
#[derive(Default)]
pub(crate) struct EnumFieldOwners {
    fields: HashSet<(TypeId, u32)>,
}

impl EnumFieldOwners {
    /// The fields of `program` the field plan proves sole holders of an enum
    /// payload. A program with no enum-typed field of an owning enum is answered
    /// without solving the plan.
    pub(crate) fn of(
        program: &HirProgram,
        ownership: &OwnershipFacts,
        clean_move_ins: &CleanMoveIns,
        owned_strings: &HashSet<(TypeId, u32)>,
    ) -> Self {
        if !holds_an_owning_enum(program) {
            return Self::default();
        }
        let dispatch = TraitDispatch::of(program);
        let returns_owned_fresh = returns_fresh::compute(program, ownership, &dispatch);
        let plan = FieldPlan::build(FieldPlanInputs {
            program,
            ownership,
            returns_owned_fresh: &returns_owned_fresh,
            dispatch: &dispatch,
            clean_move_ins,
            owned_strings,
        });
        EnumFieldOwners {
            fields: plan.enum_payload_fields(),
        }
    }

    /// `true` when field `index` of `holder` holds an enum payload only that
    /// field owns.
    pub(crate) fn contains(&self, holder: TypeId, index: u32) -> bool {
        self.fields.contains(&(holder, index))
    }

    /// The owners a test names directly, for a fixture that does not run the
    /// whole-program proof.
    #[cfg(test)]
    pub(crate) fn proving(fields: impl IntoIterator<Item = (TypeId, u32)>) -> Self {
        EnumFieldOwners {
            fields: fields.into_iter().collect(),
        }
    }
}

/// `true` when some type declares a field whose type is an enum with an owning
/// payload.
fn holds_an_owning_enum(program: &HirProgram) -> bool {
    program.types.iter().any(|(_, def)| {
        def.declared_fields().iter().any(|field| {
            matches!(&field.ty, HirType::User(held)
                if axle_hir::ty::is_owning_enum(&program.types, *held))
        })
    })
}
