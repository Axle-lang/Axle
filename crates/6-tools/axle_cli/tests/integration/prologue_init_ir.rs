//! The prologue of `main` primes what the rest of the program reads, each half
//! gated on a flag sema stamps. These hold the link between the two.
//!
//! `uses_simd` and `uses_exceptions` are written at AST-lowering time, so they
//! answer for what the source spells — `emit_body`'s doc names the hazard: a
//! `VectorBuiltin` or a `throw` reaching the final HIR by another route finds
//! its half of the prologue skipped. The third flag, `uses_hash_key`, has a
//! watchdog and a runtime sample; these two had neither.
//!
//! Each asserts the call is emitted **inside `main`**, not merely declared: a
//! declaration survives the init being skipped, which is the failure guarded.

use std::path::Path;

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// Explicit vector types, so the `VectorBuiltin` is spelled rather than
/// inferred by the auto-vectoriser.
const SIMD_SAMPLE: &str = "tests/samples/compile_pass/simd/dot_product.axle";

/// A `catch`, which is one of the three shapes stamping `uses_exceptions`.
const CATCH_SAMPLE: &str = "tests/samples/compile_pass/exceptions/catch_expr_default.axle";

/// Compile `sample` and assert `call` appears in `@main`'s own body.
///
/// The prologue is emitted at the top of `main` rather than into a static
/// initialiser, so "is the init primed" is "does that span hold the call" —
/// and the span has to be cut out, because the callee is *declared* whether or
/// not the prologue emits it.
fn assert_main_prologue_calls(sample: &str, call: &str, why: &str) {
    let path = workspace_root().join(sample);
    let ir = emit_ir_raw(&path, OptLevel::O0)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(sample).display()));

    let body: String = ir
        .lines()
        .skip_while(|l| !(l.starts_with("define") && l.contains("@main(")))
        .take_while(|l| !l.starts_with('}'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !body.is_empty(),
        "the sample must define a `main` to carry a prologue — IR:\n{ir}"
    );
    assert!(body.contains(call), "{why} — `main`'s body was:\n{body}");
}

/// `__axle_simd_init` resolves the CPU's dispatch pointers. Skipped, every
/// `__axle_simd_*` trampoline reads whatever the unprimed pointer held.
#[test]
fn test_a_program_using_simd_primes_the_dispatch_in_its_prologue() {
    assert_main_prologue_calls(
        SIMD_SAMPLE,
        &format!("call void @{}()", symbol::SIMD_INIT),
        "a program that spells a vector type must prime the SIMD dispatch in `main`",
    );
}

/// `axle_register_exception_classes` fills the name→id table
/// `axle_native_throw` consults, from the `(name_ptr, class_id)` array the
/// prologue lays out. Skipped, a throw walks past every handler to
/// `axle_unhandled_exception` and the `catch` never matches; emitted per class
/// instead of per table, the program pays a call and a string global apiece.
#[test]
fn test_a_program_that_catches_registers_its_classes_in_its_prologue() {
    assert_main_prologue_calls(
        CATCH_SAMPLE,
        &format!("call void @{}(", symbol::REGISTER_EXCEPTION_CLASSES),
        "a program with a `catch` must register its exception classes in `main`",
    );
}

/// The rows are one `.rodata` array, not a call and a `@cstr` per class: the
/// table global is what the single call reads, so its absence with the call
/// present would mean the call is handed a null pointer.
#[test]
fn test_the_registered_classes_are_one_array_global_in_main() {
    let path = workspace_root().join(CATCH_SAMPLE);
    let ir = emit_ir_raw(&path, OptLevel::O0)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(CATCH_SAMPLE).display()));
    assert!(
        ir.contains("@exception_class_table = ") || ir.contains("@exception_class_table="),
        "the prologue must lay its exception classes out as one array global — IR:\n{ir}"
    );
    assert!(
        !ir.contains(&format!("@{}(", symbol::REGISTER_EXCEPTION_CLASS)),
        "a per-class registration call survived beside the table form — IR:\n{ir}"
    );
}
