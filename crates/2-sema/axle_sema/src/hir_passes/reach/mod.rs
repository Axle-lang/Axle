//! Drop the bodies the program's entry cannot reach.
//!
//! A program built on libraries carries several times more bodies than it
//! runs, and every analysis after this point walks the whole program. The pass
//! decides once which functions a run can reach, stamps
//! [`Reach`](axle_hir::Reach) on the others and drops their bodies, so what
//! follows — the optional transforms, every analysis, codegen — is paid for
//! the program and not for its dependencies.
//!
//! It runs after the blocking checks, which must see every body: a function
//! nobody calls is still refused when it is wrong.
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
//! - `references` — what one function names: functions and types.
//! - `type_edges` — what a type brings with it: destructors, dispatch rows.
//! - `reached` — the closure from the entry over both.

mod reached;
mod references;
mod type_edges;

use axle_hir::{HirProgram, Reach};

/// Stamp and strip every function the program's entry cannot reach.
pub(crate) fn run(program: &mut HirProgram) {
    let Some(reached) = reached::ReachedSet::of(program) else {
        return;
    };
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
fn carries_a_droppable_body(f: &axle_hir::HirFunction) -> bool {
    !f.is_native && !f.is_template_body
}
