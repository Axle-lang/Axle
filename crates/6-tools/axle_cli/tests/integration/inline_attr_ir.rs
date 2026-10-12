//! IR-text guard: which inlining attribute a declaration carries at each level.
//!
//! Sema stamps a small body `Always` by size. That is a *request to fold* only
//! where nothing else inlines (`-O0`, `-O1`); from `-O2` the cost model runs and
//! must keep its verdict, so the same stamp is only a hint there. What the author
//! wrote is a demand at every level.
//!
//! Read on the **raw** module, before LLVM's passes: the attribute is the
//! compiler's statement, and once the inliner has run the declaration it
//! described may be gone.

use axle_codegen::OptLevel;

use super::support::raw_ir_at;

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
fn a_size_derived_always_is_forced_where_no_cost_model_runs() {
    for level in [OptLevel::O0, OptLevel::O1] {
        let ir = raw_ir_at(SAMPLE, level);
        assert!(
            attributes_of(&ir, "small").contains("alwaysinline"),
            "{level:?}: the always-inliner is the only inliner, so `small` must be forced"
        );
    }
}

#[test]
fn a_size_derived_always_is_only_a_hint_where_the_cost_model_runs() {
    for level in [OptLevel::O2, OptLevel::O3] {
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
