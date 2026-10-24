//! IR-text guard for `!invariant.group` on the hash-seed globals.
//!
//! The prologue stores the seed once, before any hash site can run, and nothing
//! re-stores it. The store and every load carry one group, so LLVM may answer a
//! load from the store and hoist it across calls that may write other memory —
//! without the stronger (and false) claim that the location was never written.
//! The ordering half — every read follows the store — is frozen by
//! `tools/watchdogs/check_hash_seed_before_use.sh`.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/collections/hashmap_seed_is_process_random.axle";

/// The seed loads, keyed on the label codegen gives each one, so an
/// `!invariant.group` on some other load is not counted as this one.
fn seed_loads(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|l| {
            l.contains("= load i64") && (l.contains("hash.seed.lo") || l.contains("hash.seed.hi"))
        })
        .collect()
}

#[test]
fn test_hash_seed_loads_share_the_prologue_group() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O0)
        .expect("the hash-seed sample must compile");
    let loads = seed_loads(&ir);
    assert!(
        !loads.is_empty(),
        "{SAMPLE} must load the seed, or this guards nothing — IR:\n{ir}"
    );
    let unclaimed: Vec<&str> = loads
        .iter()
        .copied()
        .filter(|l| !l.contains("!invariant.group"))
        .collect();
    assert!(
        unclaimed.is_empty(),
        "the prologue store and every seed load share one group, \
         so a load may be answered from the store — these lack it:\n{}",
        unclaimed
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    );
}
