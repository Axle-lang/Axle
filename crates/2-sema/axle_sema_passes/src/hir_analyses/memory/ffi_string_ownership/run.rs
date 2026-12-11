//! The stamping entry point: flag every local that owns a producer's fresh
//! `String` buffer and was not disqualified.

use std::collections::HashSet;

use axle_hir::program::{HirFunction, HirProgram};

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
