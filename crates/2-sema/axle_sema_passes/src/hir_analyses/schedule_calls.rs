//! The call-contract rows of the analyses table, split out of [`super::schedule`].
//!
//! [`super::schedule`] holds the ordered table; this module holds the run of it
//! that fixes what a declaration and every call site must agree on: which
//! functions are reached indirectly, the calling convention, the failure
//! transport, what a return and a parameter may claim to LLVM. The rows are
//! verbatim and contiguous: a reorder is a miscompile, and the order test of
//! [`super::schedule`] is the guard that catches it.

use axle_hir::program::HirProgram;

use axle_sema_kernel::pass::{always, no_hook, PassTier, PipelineEntry, StampPass};

use super::schedule_row::{analysis, optional, Row};
use super::*;

/// The call-contract run, spliced into the table at its own position.
pub(super) fn call_contract_rows() -> Vec<Row> {
    vec![
        // Indirectly referenced functions — read by codegen's `fastcc` choice.
        analysis!(
            "address_taken",
            address_taken::run,
            requires = &["trait_dispatch_rows"],
            flips = address_taken
        ),
        // Which functions may take `fastcc` — `Lower`: the declaration and every
        // direct call read it, and unstamped is the C convention on both sides.
        analysis!(
            "call_convention",
            call_convention::run,
            requires = &["address_taken"]
        ),
        // Which signatures may carry the failure transport — `Lower`: the
        // declaration and every call site read it, and unstamped is the plain
        // signature on both sides. The post-fault refresh of the exception
        // sets is optional, so it cannot be a `requires`: the rewrites before
        // it replace a call with its callee's unchecked happy path, so it only
        // removes raises, and a set read before it admits a transport a
        // function no longer needs, on both sides of every call alike.
        analysis!(
            "failure_record",
            failure_record::run,
            requires = &["may_throw", "address_taken"]
        ),
        // What a return may claim about its pointer — `Lower`: the declaration
        // reads it, and unstamped is no claim. After `trait_box_synth`, whose
        // shims it covers, and on the exception sets: a function `may_throw`
        // has not stamped reads as one that cannot raise, and would claim a
        // value its unwind edge leaves undefined. A set read before the
        // optional post-fault refresh, which only removes raises, claims less,
        // never more.
        analysis!(
            "return_pointer_claim",
            return_pointer_claim::run,
            requires = &["main_signature", "trait_box_synth", "may_throw"]
        ),
        // The value range of each bounded integer parameter and result — read by
        // codegen's `range` attribute. After `param_ref_attrs`, which hands the
        // parameter attributes back whole, and on the address-taken set and the
        // exception sets it gates on. Unrun states no range, the conservative
        // answer: a claim LLVM never hears costs a fact, not a value.
        optional(analysis!(
            "window_claims",
            window_claims::run,
            requires = &["param_ref_attrs", "address_taken", "may_throw"]
        )),
    ]
}
