//! Assume-utility filter — withhold the `llvm.assume` a callee cannot act on.
//!
//! Entry: a whole [`HirProgram`] with [`HirProgram::nonneg_values`] filled (`range`,
//! then `nonneg_params`). Exit: each call argument whose bound the callee was shown
//! not to use has its stamped range narrowed from `Proven` to
//! [`ProvenRange::ProvenButInert`]; codegen announces only `Proven`.
//!
//! # What the fact is
//!
//! `range` proves an interval for a call argument and codegen turns it into
//! `assume(arg >= lo)` — plus `assume(arg <= hi)` for a finite `hi` — right before the
//! call. After inlining those dominate the callee's guards and fold them away, worth
//! the instructions they cost *when the callee has a guard to fold*; when it has none,
//! they are the whole result. So the question is not "is this argument an index" but
//! the weaker one: **can the callee do anything with a bound on this parameter?** A
//! parameter indexed with, divided by, allocated by, or compared **against a
//! constant** can; one only stored, returned, added to, or compared against another
//! runtime value cannot — that last clause separating a fold from a wish, since an
//! interval decides `key < 0` and decides nothing about `key == self.keys[slot]`.
//! Every entry in `nonneg_values` was accepted by the single reader at its deposit
//! site, so this pass decides whether to *announce* a proof, never whether the entry is
//! one.
//!
//! # Why not the recognisers that already exist
//!
//! Two stamps look like they answer this and do not: `fault_summary` summarises only a
//! function whose *leading* statement is `if (P) { return null }` / `throw …`, and
//! `HirAccessor::BoundedRead` additionally requires the exact `i < 0 || i >=
//! self.<field>` shape. `nonneg_interval_upper_bound.axle` — the sample pinning these
//! assumes as load-bearing — calls a function returning `i32`, faults with `return -1`,
//! tests against a literal, and indexes nothing. Neither recogniser sees it, so keying
//! on either would delete a fact that demonstrably folds a guard.
//!
//! # Which way "conservative" runs
//!
//! Towards emitting. Withholding a fact LLVM needed loses a real bounds elision and
//! shows up as a slower binary, never a failure, so nothing downstream would report
//! it. The verdict is three-valued ([`verdict::ParamUse`]) and only a parameter
//! shown `Inert` loses its assume: an unresolved callee (indirect, trait-dispatched,
//! builtin, constructor), a body with nothing to read, and a forwarding edge the pass
//! could not record are all `Unknown` and keep it.
//!
//! A native callee keeps its assume for a second reason. The assume sits before the
//! call and dominates the **caller's** code after it too, where loop-trip and later
//! guards on the same value read it; "the callee never reads it" does not show that
//! nothing does.

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::HirProgram;

mod filter;
mod tested;
mod verdict;

#[cfg(test)]
mod tests;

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
