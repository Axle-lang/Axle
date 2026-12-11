//! The pass body: files each bound the callee provably never uses and narrows
//! the announcement on its argument.

use axle_hir::program::HirProgram;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::{filter, tested};

/// Withhold the announcement of every bound the callee was shown not to use.
///
/// The bound stays on the argument's range, so a reader tells "nothing was proved
/// here" from "a bound was proved and deliberately not announced"; the journal
/// states that this is a choice, not a gap.
pub(crate) fn run(program: &mut HirProgram) {
    let uses = tested::param_uses(program);
    let inert = filter::inert_arguments(program, &uses);
    filter::narrow_inert_arg_ranges(program, &inert);
    for node in inert {
        record(move || Decision {
            pass: "assume_utility",
            function: None,
            node: Some(node),
            subject: Subject::Assume,
            outcome: Outcome::Declined(Blocker::ProvenButNothingWouldUseIt),
            detail: "bound proven; no consumer compares, branches on or indexes with it"
                .to_string(),
        });
    }
}
