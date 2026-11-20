//! Settling the destructors' enum teardowns against the final field plan.
//!
//! Pipeline role: the `drop_insertion` prologue, right after the one field-plan
//! solve and before any body is walked. Entry: destructor bodies carrying every
//! candidate enum teardown `synth_dtor` wrote, and the plan solved over the
//! transformed program. Exit: bodies carrying exactly the teardowns the plan
//! proves, or an internal error where the two still disagree.
//!
//! The non-enum releases are decided by the field's type, so the plan cannot
//! refute them; what it can show is a sole-held field whose holder has no
//! destructor, a leak at teardown. That one is filed as a declared leak
//! ([`LeakReason::HolderWithoutDestructor`]) and reported under the ownership
//! audit rather than refused.

use axle_diagnostics::Span;
use axle_hir::{FieldSlot, HirProgram, TypeId};

use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::ownership::decide::{
    FieldClaim, FieldClaimCheck, FieldOwner, FieldScope, LeakReason,
};

use crate::error::SemanticError;
use crate::hir_builder::synth_dtor::enum_teardown::{proven_teardowns, prune, TeardownClaims};
use crate::hir_passes::memory::drop_insertion::decision::{FieldDecisions, FieldSite};
use crate::hir_passes::memory::drop_insertion::fields::field_plan::FieldPlan;
use crate::hir_passes::memory::drop_insertion::ledger::release_audit;

/// What a diagnostic calls a field index its holder does not declare.
const UNNAMED_FIELD: &str = "<undeclared field>";

/// Prune the candidates `plan` does not prove from `program`'s destructors,
/// then push an error for every claim the two sides still disagree on.
pub(in super::super) fn settle(
    program: &mut HirProgram,
    plan: &FieldPlan,
    ownership: &OwnershipFacts,
    errors: &mut Vec<SemanticError>,
) {
    let proven = proven_teardowns(program, plan.enum_payload_fields());
    prune(program, &proven);
    let check = TeardownClaims::of(program, ownership, &proven).verify(&proven);
    report(program, &check, errors);
    let teardowns = untorn_fields(program, plan);
    release_audit::report_field_decisions("teardown", &teardowns, &[], &program.types);
}

/// One internal error per finding of `check`, ordered as the check orders them.
fn report(
    program: &HirProgram,
    check: &FieldClaimCheck<TypeId, u32>,
    errors: &mut Vec<SemanticError>,
) {
    for claim in &check.claimed_not_sole {
        let at = FieldDescription::of(program, claim);
        errors.push(SemanticError::enum_teardown_not_sole(
            at.holder, at.field, at.span,
        ));
    }
    for claim in &check.sole_not_torn_down {
        let at = FieldDescription::of(program, claim);
        errors.push(SemanticError::enum_teardown_missing(
            at.holder, at.field, at.span,
        ));
    }
}

/// What a diagnostic names a claimed field by.
struct FieldDescription<'a> {
    holder: &'a str,
    field: &'a str,
    span: Span,
}

impl<'a> FieldDescription<'a> {
    /// The holder's name, the field's name and its declaration. A field index
    /// the holder does not declare is pointed at the holder's destructor, the
    /// body the claim was read from.
    fn of(program: &'a HirProgram, claim: &FieldClaim<TypeId, u32>) -> Self {
        let def = program.type_def(claim.class);
        if let Some(field) = def.declared_fields().get(claim.field as usize) {
            return FieldDescription {
                holder: def.name(),
                field: field.name.as_str(),
                span: field.span,
            };
        }
        let destructor_span = program
            .functions
            .iter()
            .find(|f| f.kind.destructor_class() == Some(claim.class))
            .map_or(Span::new(0, 0), |destructor| destructor.span);
        FieldDescription {
            holder: def.name(),
            field: UNNAMED_FIELD,
            span: destructor_span,
        }
    }
}

/// The declared leak of each field the plan proves sole-held and releases by
/// its type whose holder has no destructor: its final value is never freed.
fn untorn_fields(program: &HirProgram, plan: &FieldPlan) -> FieldDecisions {
    let destructors = program.destructor_classes();
    let leaked = FieldOwner::Leaked {
        reason: LeakReason::HolderWithoutDestructor,
    };
    let mut decisions = FieldDecisions::new();
    for FieldSlot { origin, index } in plan.type_released_fields() {
        if destructors.contains(&origin) {
            continue;
        }
        let site = FieldSite {
            holder: origin,
            field: index,
            scope: FieldScope::Teardown,
        };
        // The plan lists each field once, so no filing is ever held.
        let _first_verdict = decisions.file(site, leaked);
    }
    decisions
}
