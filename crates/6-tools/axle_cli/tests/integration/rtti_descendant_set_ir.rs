//! IR-text guard for the size of the accept set an `x is C` check compares
//! against.
//!
//! The run is the other half and it is in
//! `tests/samples/compile_pass/oop/is_check_three_level_chain.axle`, whose exit
//! code says whether every membership answer is right. What an exit code cannot
//! say is *how* the answer was reached: a set built by walking the inheritance
//! index at emission time and a set read off `ClassFacts::descendants` agree on
//! that program and disagree the moment sema mints a class after the closure is
//! stamped. The count is what separates them, and it is why this reads the IR.
//!
//! Counted over the whole module rather than per site, because the mapping from
//! an `is` expression to its block survives no optimisation and the module-wide
//! total is the same arithmetic: each check emits one comparison per member of
//! its target's accept set, joined by `or`.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/oop/is_check_three_level_chain.axle";

/// `Root ← Mid ← Leaf`, with `Other ← Root` beside `Mid`. So the accept sets
/// are `Root: {Root, Mid, Leaf, Other}`, `Mid: {Mid, Leaf}`, `Leaf: {Leaf}`,
/// `Other: {Other}` — 8 comparisons for one check against each target.
const ACCEPT_SET_SIZES: usize = 4 + 2 + 1 + 1;

/// The sample asks all four questions of all four instances.
const CHECKS_PER_TARGET: usize = 4;

fn count(ir: &str, needle: &str) -> usize {
    ir.lines().filter(|l| l.contains(needle)).count()
}

#[test]
fn test_an_is_check_compares_against_its_target_s_transitive_descendants() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O0)
        .expect("the inheritance-chain sample must compile");

    let comparisons = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("%rtti_is_check") && l.contains(" = icmp eq "))
        .count();
    assert_eq!(
        comparisons,
        CHECKS_PER_TARGET * ACCEPT_SET_SIZES,
        "each `is` emits one comparison per member of its target's accept set. \
         Fewer means the descendant closure lost a member — a subclass that \
         should have matched answers false. More means it gained one, and an \
         unrelated instance is read at the target's layout — IR:\n{ir}"
    );

    // The joins pin the other half of the arithmetic: a chain of N members is
    // N comparisons and N-1 `or`s, so 16 checks over sets summing to 8 members
    // each round are 32 comparisons and 16 joins. Without this, one check
    // against `Root` with a 5-member set and one against `Leaf` with none would
    // add up to the same total.
    let joins = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("%rtti_is_check") && l.contains(" = or i1 "))
        .count();
    assert_eq!(
        joins,
        CHECKS_PER_TARGET * (ACCEPT_SET_SIZES - CHECKS_PER_TARGET),
        "a check against an N-member set emits N-1 joins — IR:\n{ir}"
    );

    // Non-vacuity: the accept sets are read from a tag that is actually stored,
    // so a class whose header was dropped would make every comparison above
    // read a field.
    assert!(
        count(&ir, "rtti_tag_ptr") > 0 && count(&ir, "store i32") > 0,
        "the sample must emit tag slots and their stores — IR:\n{ir}"
    );
}
