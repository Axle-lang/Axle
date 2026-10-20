//! IR guards for where a collection's growth path lives.
//!
//! `HashMap.__rehashInto` is declared `@heat(cold)`, so the inline decision
//! answers `Never` for it and the declaration reaches LLVM as `cold noinline`.
//! Folded into the hot loop instead, each call site would carry the allocation,
//! the re-hash loop and the release of the old table. Read on the `-O3` module,
//! where an inlined helper leaves neither a definition nor a call.
//!
//! `ArrayList.__growTo` is the opposite decision: an out-of-line helper takes
//! the list by address, and a list the escape analysis kept on the stack would
//! then stay in memory, so the guard reads that `main` holds no `alloca` of it.
//! The hot half (`add` / `put` folded into the caller) is held by the samples'
//! exit codes, which a growth that lost an element turns red.

use axle_codegen::OptLevel;

use super::support::{attribute_group, emit_ir, workspace_root};

const ARRAYLIST: &str =
    "tests/samples/compile_pass/collections/arraylist_growth_keeps_the_list_in_registers.axle";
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

/// The body of `main`, from its `define` line to the closing brace.
fn main_body(ir: &str) -> Vec<&str> {
    ir.lines()
        .skip_while(|l| !(l.starts_with("define") && l.contains("@main(")))
        .take_while(|l| *l != "}")
        .collect()
}

#[test]
fn test_collection_growth_arraylist_stack_list_stays_in_registers() {
    let ir = emit_ir(&workspace_root().join(ARRAYLIST), OptLevel::O3)
        .unwrap_or_else(|e| panic!("-O3 emit of {ARRAYLIST}: {e}"));
    let pinned: Vec<&str> = main_body(&ir)
        .into_iter()
        .filter(|l| l.contains(" alloca ") && l.contains("ArrayList"))
        .collect();
    assert!(
        pinned.is_empty(),
        "the list is held in memory instead of registers: {pinned:?}"
    );
}

#[test]
fn test_collection_growth_hashmap_rehash_is_cold_and_out_of_line() {
    assert_helper_is_cold_and_called(HASHMAP, "__rehashInto");
}
