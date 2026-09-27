//! IR guard: a function declared `@heat(cold)` stays a call, off its hot caller.
//!
//! Its body is small enough for the inline decision's `Always` tier, which
//! would fold it into every caller at every level; `@heat(cold)` must win over that,
//! and must reach LLVM as `cold` (the caller's block laid out as unlikely) and
//! `noinline` (the optimiser does not undo the choice). Read on the `-O3`
//! module, where an inlined body would leave no call behind. A one-expression
//! body is opened by sema's own trivial inliner before LLVM sees a call, so it
//! is held separately: the declaration must stop that substitution too. An
//! enum method is lowered by its own builder, so it is held on its own as well.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/functions/cold_annotation.axle";

/// The attribute group a `define` line names, e.g. `#7` → the text of
/// `attributes #7 = { … }`.
fn attributes_of<'a>(ir: &'a str, define: &str) -> &'a str {
    let group = define
        .rsplit_once('#')
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no attribute group on `{define}`"));
    let head = format!("attributes #{group} = {{");
    ir.lines()
        .find(|l| l.starts_with(&head))
        .unwrap_or_else(|| panic!("no `{head}` line"))
}

#[test]
fn test_cold_annotation_keeps_a_small_function_out_of_line() {
    let ir = emit_ir(&workspace_root().join(SAMPLE), OptLevel::O3)
        .expect("-O3 emit of the cold annotation sample");
    let define = ir
        .lines()
        .find(|l| l.starts_with("define") && l.contains("@sumWindow("))
        .expect("`sumWindow` is inlined away: no definition left in the module");
    let attributes = attributes_of(&ir, define);
    assert!(
        attributes.contains(" cold"),
        "`@heat(cold)` does not reach LLVM as `cold`: {attributes}"
    );
    assert!(
        attributes.contains("noinline"),
        "`@heat(cold)` does not reach LLVM as `noinline`: {attributes}"
    );
    assert!(
        ir.lines()
            .any(|l| l.contains("call") && l.contains("@sumWindow(")),
        "nothing calls `sumWindow`: the cold body is folded into its caller"
    );
}

#[test]
fn test_cold_annotation_keeps_a_trivial_function_a_call() {
    let ir = emit_ir(&workspace_root().join(SAMPLE), OptLevel::O3)
        .expect("-O3 emit of the cold annotation sample");
    assert!(
        ir.lines()
            .any(|l| l.contains("call") && l.contains("@bump(")),
        "nothing calls `bump`: the cold one-expression body is substituted into its caller"
    );
}

#[test]
fn test_cold_annotation_on_an_enum_method_reaches_llvm() {
    let ir = emit_ir(&workspace_root().join(SAMPLE), OptLevel::O3)
        .expect("-O3 emit of the cold annotation sample");
    let define = ir
        .lines()
        .find(|l| l.starts_with("define") && l.contains("@Mode.penalty("))
        .expect("`Mode.penalty` is inlined away: no definition left in the module");
    let attributes = attributes_of(&ir, define);
    assert!(
        attributes.contains(" cold") && attributes.contains("noinline"),
        "`@heat(cold)` on an enum method does not reach LLVM as `cold noinline`: {attributes}"
    );
}
