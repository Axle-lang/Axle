//! IR guard: the growth path of `ArrayList.add` and `HashMap.put` stays out of line.
//!
//! The growth helper is declared `@heat(cold)`, so the inline decision answers
//! `Never` for it and the declaration reaches LLVM as `cold noinline`. Folded
//! into the hot loop instead, each call site would carry the allocation, the
//! copy or re-hash loop and the release of the old buffer. Read on the `-O3`
//! module, where an inlined helper leaves neither a definition nor a call; the
//! hot half (`add` / `put` folded into the caller) is held by the sample's exit
//! code, which a growth that lost an element turns red.

use axle_codegen::OptLevel;

use super::support::{attribute_group, emit_ir, workspace_root};

const ARRAYLIST: &str =
    "tests/samples/compile_pass/collections/arraylist_growth_stays_out_of_line.axle";
const HASHMAP: &str =
    "tests/samples/compile_pass/collections/hashmap_growth_stays_out_of_line.axle";

/// The helper must survive as a definition carrying `cold` and `noinline`, and
/// something must still call it.
fn assert_helper_is_cold_and_called(sample: &str, helper: &str) {
    let ir = emit_ir(&workspace_root().join(sample), OptLevel::O3)
        .unwrap_or_else(|e| panic!("-O3 emit of {sample}: {e}"));
    let define = ir
        .lines()
        .find(|l| l.starts_with("define") && l.contains(helper))
        .unwrap_or_else(|| panic!("`{helper}` was folded into its callers:\n{ir}"));
    let attributes = attribute_group(&ir, define);
    assert!(
        attributes.contains(" cold") && attributes.contains("noinline"),
        "`{helper}` does not reach LLVM as `cold noinline`: {attributes}"
    );
    assert!(
        ir.lines().any(|l| l.contains("call") && l.contains(helper)),
        "nothing calls `{helper}`"
    );
}

#[test]
fn test_collection_growth_arraylist_grow_is_cold_and_out_of_line() {
    assert_helper_is_cold_and_called(ARRAYLIST, "__growTo");
}

#[test]
fn test_collection_growth_hashmap_rehash_is_cold_and_out_of_line() {
    assert_helper_is_cold_and_called(HASHMAP, "__rehashInto");
}
