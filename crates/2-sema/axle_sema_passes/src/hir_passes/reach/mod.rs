//! Drop the bodies the program's entry cannot reach.
//!
//! A program built on libraries carries several times more bodies than it runs,
//! and every analysis after this point walks the whole program. The pass
//! decides once which functions a run can reach, stamps [`Reach`] on the others
//! and drops their bodies, so what follows — the optional transforms, every
//! analysis, codegen — is paid for the program and not for its dependencies.
//!
//! It runs twice. [`run`] comes after the blocking checks, which judge every
//! body of the crate being built: a function nobody calls is still refused
//! when it is wrong. [`drop_unjudged`] comes before them and drops what they
//! do not judge, a dependency's bodies that neither the entry nor the built
//! crate reaches, so the checks and the transforms interleaved with them are
//! paid for the program too.
//!
//! A third door, [`drop_unemittable`], drops on another ground: a carried
//! library body codegen cannot lower, whose verdict the blocking check
//! `carried_element_ops` owns. It runs in every build, a dump included.
//!
//! A step between the two may mint a call the first verdict could not see.
//! [`run`] refuses a function it reaches whose body is gone, by name, so the
//! failure is a compiler error and never an undefined symbol.
//!
//! # Which way the approximation runs
//!
//! The set is an over-approximation of what runs, and each rule errs towards
//! keeping a body ([`reached`]). The other direction is not silent: an
//! unreached function is emitted as a declaration, so a body dropped by
//! mistake is an undefined symbol at the link, never a program that behaves
//! differently.
//!
//! Entry: a program that passed the blocking checks, with `async` functions
//! lowered. Exit: every function the entry cannot reach is stamped and
//! bodiless; a program with no entry point is left whole.
//!
//! - [`references`] — what one function names: functions and types.
//! - [`type_edges`] — what a type brings with it: destructors, dispatch rows.
//! - [`reached`] — the closure from the entry over both.

mod reached;
mod references;
mod type_edges;

#[cfg(test)]
mod tests;

use axle_hir_core::verdict::Reach;

use axle_hir::program::{HirFunction, HirProgram};

use crate::error::SemanticError;
use crate::hir_analyses::template_body;
use crate::hir_checks::carried_element_ops::UnemittableBodies;

use reached::ReachedSet;
pub(crate) use reached::Roots;
pub(in crate::hir_passes) use references::BodyReferences;
pub(in crate::hir_passes) use type_edges::TypeEdges;

/// Stamp and strip every function the program's entry cannot reach.
///
/// A function the entry reaches whose body [`drop_unjudged`] already dropped is
/// reported: a step in between minted a call to it.
pub(crate) fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) {
    let Some(reached) = ReachedSet::of(program, Roots::Entered) else {
        return;
    };
    let revived = program
        .functions
        .iter()
        .enumerate()
        .filter(|(index, f)| reached.holds(*index) && f.reach == Reach::Unreached);
    for (_, f) in revived {
        errors.push(SemanticError::reached_body_already_dropped(&f.name, f.span));
    }
    strip_unreached(program, &reached);
}

/// Strip to a declaration every carried library body codegen cannot lower:
/// one that applies an operation to a value without a machine word, or calls
/// a carried body that does ([`UnemittableBodies`]).
///
/// Run once the blocking checks passed, which refused every user call into
/// such a body, and in every build: a dump keeps unreached bodies, but no
/// build may hand codegen a body it cannot lower.
pub(crate) fn drop_unemittable(program: &mut HirProgram) {
    let unemittable = UnemittableBodies::of(program);
    for function in &mut program.functions {
        if unemittable.holds(function.id) {
            function.set_reach(Reach::Unreached);
        }
    }
}

/// Stamp and strip, before the blocking checks, every function `roots` and
/// their closure do not reach: the bodies the checks are not asked to judge.
pub(crate) fn drop_unjudged(program: &mut HirProgram, roots: Roots) {
    if let Some(reached) = ReachedSet::of(program, roots) {
        strip_unreached(program, &reached);
    }
}

/// Stamp every function the closure leaves out.
///
/// Which bodies may be dropped reads `is_template_body`, whose official stamp
/// comes from `run_analyses` after this pass; an instance cloned from its
/// template still carries the template's `true` until then, and would be kept
/// and emitted unreached. The flag is taken here from the same analysis, so the
/// verdict does not depend on what ran before.
fn strip_unreached(program: &mut HirProgram, reached: &ReachedSet) {
    template_body::run(program);
    let unreached = program
        .functions
        .iter_mut()
        .enumerate()
        .filter(|(index, f)| !reached.holds(*index) && carries_a_droppable_body(f));
    for (_, function) in unreached {
        function.set_reach(Reach::Unreached);
    }
}

/// `true` for a function whose body this build would otherwise analyse and
/// emit. A native has none, and a generic template is never emitted: its
/// instances are functions of their own, judged like any other.
fn carries_a_droppable_body(f: &HirFunction) -> bool {
    !f.is_native && !f.is_template_body
}
