//! IR-text guard: at `-O1` a small helper is folded **per call site**, not
//! copied into every one.
//!
//! Sema marks the sample's `probe` `InlineHint::Always` by size, and codegen
//! used to turn that into a forced `alwaysinline` at `-O1` — the always-inliner
//! copies the body into every site, and the `-O1` pipeline carries no InstCombine
//! or GVN to fold the bounds guards the copies re-emit, so a helper read eight
//! times multiplied the caller's `icmp` count by eight. `-O1` now runs the
//! cost-model inliner beside the canonicalisation and the mark is an
//! `inlinehint`, so the model weighs each site against the call it would remove.
//!
//! The count inside `main` is the witness: a forced fold leaves one guard per
//! read at every site, a weighed one leaves the guards in `probe` where the call
//! stays. Read off the **emitted** module — the pipeline is what this guards, so
//! the raw module (no pass run) cannot show it.

use axle_codegen::OptLevel;

use super::support::{emit_ir, function_body, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/o1_repeated_small_helper.axle";

/// The eight call sites `main` makes to `probe`, each of which a forced fold
/// would copy `probe`'s dozen bounds guards into.
const SITES: usize = 8;

/// Compare instructions in `body`, anchored on the SSA definition form
/// (`%name = icmp …`) so a register named `%icmp` or a symbol cannot be
/// miscounted.
fn count_icmps(body: &str) -> usize {
    body.lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with('%') && trimmed.contains(" = icmp ")
        })
        .count()
}

#[test]
fn test_o1_does_not_fold_a_small_helper_into_every_call_site() {
    let ir = emit_ir(&workspace_root().join(SAMPLE), OptLevel::O1)
        .expect("the sample must reach codegen at -O1");
    let main = function_body(&ir, "main");

    // Non-vacuity: `main` carries a real body, so a count below the site number
    // is the model declining, not an empty function.
    assert!(
        main.lines().count() > 1,
        "`main` has no body — the sample never reached codegen:\n{ir}"
    );

    let icmps = count_icmps(main);
    assert!(
        icmps < SITES,
        "a forced `alwaysinline` copies each of `probe`'s bounds guards into \
         every one of the {SITES} call sites, so `main` would carry at least \
         {SITES} `icmp`; the cost-model inliner weighs each site and does not. \
         Got {icmps}:\n{main}"
    );
}
