//! IR-text guard: which inlining attribute a declaration carries at each level.
//!
//! Sema stamps a small body `Always` by size. That is a *request to fold* only
//! where no cost model runs: `-O0` runs no pass at all, so the stamp is a record
//! nothing acts on, and from `-O1` the cost-model inliner must keep its verdict,
//! so the same stamp is only a hint there. What the author wrote is a demand at
//! every level.
//!
//! Read on the **raw** module, before LLVM's passes: the attribute is the
//! compiler's statement, and once the inliner has run the declaration it
//! described may be gone.

use axle_codegen::OptLevel;

use super::support::{ir_at, raw_ir_at};

const SAMPLE: &str = "tests/samples/compile_pass/optimization/inline_size_hint_and_demand.axle";

/// The attribute group a function's `define` line names, resolved to its text.
fn attributes_of(ir: &str, function: &str) -> String {
    let define = ir
        .lines()
        .find(|l| l.starts_with("define ") && l.contains(&format!("@{function}(")))
        .unwrap_or_else(|| panic!("the module defines `{function}`"));
    let group = define
        .rsplit('#')
        .next()
        .and_then(|tail| tail.split_whitespace().next())
        .unwrap_or_else(|| panic!("`{function}` names an attribute group"));
    ir.lines()
        .find(|l| l.starts_with(&format!("attributes #{group} =")))
        .unwrap_or_else(|| panic!("attribute group #{group} is declared"))
        .to_owned()
}

#[test]
fn a_size_derived_always_is_forced_where_no_pass_runs() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O0);
    assert!(
        attributes_of(&ir, "small").contains("alwaysinline"),
        "O0 runs no pass, so the size-derived stamp stays a forced record"
    );
}

#[test]
fn a_size_derived_always_is_only_a_hint_where_the_cost_model_runs() {
    for level in [OptLevel::O1, OptLevel::O2, OptLevel::O3] {
        let ir = raw_ir_at(SAMPLE, level);
        let small = attributes_of(&ir, "small");
        assert!(
            small.contains("inlinehint") && !small.contains("alwaysinline"),
            "{level:?}: the cost model decides `small`, nudged by a hint:\n{small}"
        );
    }
}

#[test]
fn an_authored_demand_is_forced_at_every_level() {
    for level in [OptLevel::O0, OptLevel::O1, OptLevel::O2, OptLevel::O3] {
        let ir = raw_ir_at(SAMPLE, level);
        assert!(
            attributes_of(&ir, "forced").contains("alwaysinline"),
            "{level:?}: `@inline(always)` is a demand, not an estimate"
        );
    }
}

#[test]
fn an_authored_refusal_is_kept_out_of_line_at_every_level() {
    for level in [OptLevel::O0, OptLevel::O2] {
        let ir = raw_ir_at(SAMPLE, level);
        assert!(
            attributes_of(&ir, "kept").contains("noinline"),
            "{level:?}: `@inline(never)` must survive"
        );
    }
}

/// The attribute is the compiler's statement; the optimised module is where it
/// has to hold. After the whole pipeline at the levels that inline hardest, a
/// `@inline(never)` function is still a `define` of its own that its callers
/// reach by a call, while the `@inline(always)` twin it was written beside has
/// been folded into them: without the second half, a pipeline that inlined
/// nothing at all would pass the first.
#[test]
fn an_authored_refusal_survives_the_optimised_module() {
    for level in [OptLevel::O2, OptLevel::O3] {
        let ir = ir_at(SAMPLE, level);
        let defined = |name: &str| {
            ir.lines()
                .any(|l| l.starts_with("define ") && l.contains(&format!("@{name}(")))
        };
        let called = |name: &str| {
            ir.lines().any(|l| {
                !l.starts_with("define ") && l.contains("call ") && l.contains(&format!("@{name}("))
            })
        };
        assert!(
            defined("kept"),
            "{level:?}: `@inline(never)` keeps its own `define`"
        );
        assert!(
            called("kept"),
            "{level:?}: its callers still reach it by a call"
        );
        assert!(
            !called("forced"),
            "{level:?}: `@inline(always)` is folded into its callers, which proves the \
             pipeline inlines and gives the assertions above their meaning"
        );
    }
}
