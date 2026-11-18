//! IR guard: an `extern "C"` export keeps the C calling convention.
//!
//! C code outside the program calls the exported symbol with the C convention,
//! so a `fastcc` definition disagrees with every external caller. The verdict
//! is sema's `call_convention` stamp; this reads the module codegen emitted from
//! it, on the definition and on the in-program call site. A plain helper of the
//! same module still takes `fastcc`, so the guard holds on a build that grants
//! the private convention at all.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/ffi/extern_export_keeps_the_c_convention.axle";
const EXPORT: &str = "@axle_twice_plus(";
const HELPER: &str = "@doubled(";

/// The emitted module's `define` line for `symbol`.
fn define_of<'a>(ir: &'a str, symbol: &str) -> &'a str {
    ir.lines()
        .find(|l| l.starts_with("define") && l.contains(symbol))
        .unwrap_or_else(|| panic!("no definition of `{symbol}` in the module:\n{ir}"))
}

#[test]
fn test_extern_export_keeps_the_c_convention_on_its_definition_and_call() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O0)
        .expect("-O0 emit of the export convention sample");
    let export = define_of(&ir, EXPORT);
    assert!(
        !export.contains("fastcc"),
        "an exported symbol must keep the C convention: {export}"
    );
    assert!(
        ir.lines()
            .filter(|l| l.contains("call") && l.contains(EXPORT))
            .all(|l| !l.contains("fastcc")),
        "a call to the export must use the convention its definition has:\n{ir}"
    );
    let helper = define_of(&ir, HELPER);
    assert!(
        helper.contains("fastcc"),
        "the plain helper takes the private convention, so the build grants it: {helper}"
    );
}
