//! The stamping entry points: flag every local that owns a producer's fresh
//! `String` buffer and was not disqualified.

use std::collections::HashSet;

use axle_hir::{HirFunction, HirProgram};

use super::array_elems;
use super::candidates::collect_candidates;
use super::disqualify::disqualified_locals;
use super::facts::OwnedStringFacts;

pub(crate) fn compute(program: &mut HirProgram) {
    // Attestation is coupled to the work: the bit is flipped here, in the
    // pass that does it, so the two cannot drift.
    program.mark_analysis_ran(|ran| &mut ran.ffi_string_ownership);

    let facts = OwnedStringFacts::build(program);

    for f in program.iter_user_functions_mut() {
        annotate(f, &facts);
    }
}

/// The array half — upgrade the element cleanup of every local `string[]`
/// proven to own its payloads. See [`array_elems`].
///
/// A separate entry point from [`compute`] because it **rewrites** release
/// statements rather than stamping a flag: the caller runs it only once the
/// blocking checks have passed, where [`compute`]'s stamping walk is safe
/// on a rejected HIR.
pub(crate) fn compute_array_elems(program: &mut HirProgram) {
    array_elems::compute(program);
}

fn annotate(f: &mut HirFunction, facts: &OwnedStringFacts) {
    let mut candidates: HashSet<u32> = HashSet::new();
    collect_candidates(f, facts, &mut candidates);
    if candidates.is_empty() {
        return;
    }
    let disqualified = disqualified_locals(f, &candidates, facts);
    for local in f.locals.iter_mut() {
        if candidates.contains(&local.id.0) && !disqualified.contains(&local.id.0) {
            local.set_owns_ffi_string(true);
        }
    }
}
