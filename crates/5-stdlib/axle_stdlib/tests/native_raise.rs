//! The stdlib build's fallibility crossing, tested from outside the build
//! script.
//!
//! A build script's own `#[cfg(test)]` items never execute, so the guard is
//! compiled here as well (`#[path]`, the shape
//! `tests/wait_export_method_links.rs` established). The fixture is the
//! inverted shape the ledger records: a shim whose body reaches `raise` while
//! the `.axle` declaration carries no `!`.

#[path = "../build_modules/native_raise.rs"]
mod native_raise;

use std::path::Path;

use native_raise::{crossing_issue, raising_functions, FallibleShim};

fn raising_shim(body: &str) -> String {
    format!("#[axle_native]\nfn __axle_stdlib_text_boom(_err: *mut AxleException) {{\n{body}\n}}\n")
}

fn crossing(raises: bool, exc_ptr_count: usize, throws_empty: bool) -> Option<String> {
    crossing_issue(FallibleShim {
        raises,
        exc_ptr_count,
        throws_empty,
        description: "free function `boom`",
        symbol: "__axle_stdlib_text_boom",
        axle_file: Path::new("native/text/text.rs"),
    })
}

/// The inverted fixture: the shim raises, the declaration names no class, so
/// codegen emits no poll. The build must refuse it.
#[test]
fn test_raising_shim_without_bang_is_refused() {
    let file = syn::parse_file(&raising_shim(
        "    AxleException::raise(\"IllegalArgumentException\", \"boom\");",
    ))
    .expect("the fixture parses");
    assert!(
        raising_functions(&file).contains("__axle_stdlib_text_boom"),
        "the shim's own call to raise must be seen"
    );
    let refusal = crossing(true, 1, true).expect("a `!`-less declaration must be refused");
    assert!(
        refusal.contains("carries no `!` clause"),
        "the refusal names the missing clause, got: {refusal}"
    );
}

/// Control for the fixture: the same raise with a declared class is the
/// contract the compiler reads, so the crossing accepts it.
#[test]
fn test_raising_shim_with_bang_is_accepted() {
    assert!(crossing(true, 1, false).is_none());
}

/// The placeholder is the other half: a raising shim without the
/// codegen-omitted `*mut AxleException` is refused even when the declaration
/// names its class.
#[test]
fn test_raising_shim_without_exception_ptr_is_refused() {
    let refusal =
        crossing(true, 0, false).expect("a raising shim must carry the error placeholder");
    assert!(
        refusal.contains("*mut AxleException"),
        "the refusal names the missing placeholder, got: {refusal}"
    );
}

/// The reachability half: a same-file helper that raises makes its caller
/// fallible. Without the fixpoint the shim's own syntax names no raise.
#[test]
fn test_raise_through_a_same_file_helper_marks_the_shim() {
    let src = "\
fn refuse() {
    AxleException::io_exception(\"nope\");
}
#[axle_native]
fn __axle_stdlib_text_boom(_err: *mut AxleException) {
    refuse();
}
";
    let file = syn::parse_file(src).expect("the fixture parses");
    let raising = raising_functions(&file);
    assert!(raising.contains("refuse"));
    assert!(
        raising.contains("__axle_stdlib_text_boom"),
        "the shim calls the raiser, so it is fallible too"
    );
}

/// Non-vacuity: a shim that reaches nothing named a raise helper stays out of
/// the set, so the assertion above is about reachability and not about every
/// function being marked.
#[test]
fn test_a_shim_without_a_raise_is_not_marked() {
    let file = syn::parse_file(&raising_shim("    let _ = 1;")).expect("the fixture parses");
    assert!(!raising_functions(&file).contains("__axle_stdlib_text_boom"));
}
