//! Formatting-directive tests — `// fmt: off` / `// fmt: on` /
//! `// fmt-ignore` (`comments.rs` region scan + `lower::top_item_doc`).
//!
//! A directive is a promise that the author's bytes are load-bearing — a
//! SPIR-V table, a LUT — so the item they guard must come back
//! byte-for-byte, and the directives themselves must survive as the
//! ordinary comments they are so the region is found again on the next
//! pass.

use axle_fmt::{format_source, FmtConfig};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

/// Assert the snippet formats to `expected` and that re-formatting is a
/// no-op — the fixed point the directives especially depend on, since the
/// region must be re-detected from the marker the formatter re-emitted.
fn assert_formats(src: &str, expected: &str) {
    let once = fmt(src);
    assert_eq!(once, expected, "first format");
    let twice = fmt(&once);
    assert_eq!(twice, once, "formatting must be idempotent");
}

#[test]
fn test_fmt_off_preserves_a_table_byte_for_byte() {
    assert_formats(
        "fn f() : void {}\n\n// fmt: off\nconst SPIRV : i32[3] = [   1,    2,\n      3  ];\n// fmt: on\n\nfn g() : void {}\n",
        "fn f() : void {}\n\n// fmt: off\nconst SPIRV : i32[3] = [   1,    2,\n      3  ];\n// fmt: on\n\nfn g() : void {}\n",
    );
}

#[test]
fn test_fmt_off_without_on_runs_to_end_of_file() {
    assert_formats(
        "// fmt: off\nfn   f( a : i32 ) : i32 { return a; }\n",
        "// fmt: off\nfn   f( a : i32 ) : i32 { return a; }\n",
    );
}

#[test]
fn test_fmt_ignore_skips_the_next_item_only() {
    assert_formats(
        "// fmt-ignore\nfn   ugly( a:i32 ):i32{return a;}\n\nfn other( b : i32 ) : i32 { return b; }\n",
        "// fmt-ignore\nfn   ugly( a:i32 ):i32{return a;}\n\nfn other(b : i32) : i32 {\n    return b;\n}\n",
    );
}

#[test]
fn test_fmt_off_item_keeps_its_leading_markers_verbatim() {
    // The declaration span opens ahead of the annotations and `pub`, so
    // the slice carries whatever precedes the keyword — a marker the
    // directive guarded is not dropped.
    assert_formats(
        "// fmt: off\npub const LUT : i32[2] = [ 1,\n   2 ];\n// fmt: on\n",
        "// fmt: off\npub const LUT : i32[2] = [ 1,\n   2 ];\n// fmt: on\n",
    );
}

#[test]
fn test_directive_inside_a_function_is_an_ordinary_comment() {
    // Regions bind at item granularity: inside a block the marker re-emits
    // as the remark it is and the statements keep the canonical layout.
    assert_formats(
        "fn f() : void {\n    // fmt: off\n    let x=1;\n}\n",
        "fn f() : void {\n    // fmt: off\n    let x = 1;\n}\n",
    );
}

/// An item whose first brace comes before its terminating `;` is sliced through
/// the `;`, not only to the brace: both forms must come back re-parsable.
#[test]
fn test_fmt_off_keeps_the_semicolon_of_an_item_with_a_brace() {
    assert_formats(
        "// fmt: off\nuse std::{a, b};\nconst P : Point = Point { x: 1, y: 2 };\n// fmt: on\n",
        "// fmt: off\nuse std::{a, b};\nconst P : Point = Point { x: 1, y: 2 };\n// fmt: on\n",
    );
}

/// A string literal may span lines, and its trailing spaces are part of its value.
#[test]
fn test_fmt_off_keeps_trailing_spaces_inside_a_multi_line_string() {
    let src = "// fmt: off\nconst S : string = \"a   \nb\";\n// fmt: on\n";
    assert_formats(src, src);
}

/// The `use` sort leaves a fenced run in the order the author wrote it.
#[test]
fn test_fmt_off_run_of_imports_is_not_reordered() {
    let src = "// fmt: off\n\nuse zeta::a;\nuse alpha::b;\n";
    assert_formats(src, src);
}

/// A marker written after code on its line is prose, whatever it says.
#[test]
fn test_a_trailing_directive_changes_nothing() {
    assert_formats(
        "const A : i32  =  1; // fmt: off\nfn   g( ) : void {}\n",
        "const A : i32 = 1; // fmt: off\nfn g() : void {}\n",
    );
}

/// A directive inside a body is an ordinary comment and fences nothing after the
/// item that holds it.
#[test]
fn test_an_unpaired_directive_in_a_body_does_not_fence_later_items() {
    assert_formats(
        "fn a() : void {\n    // fmt: off\n    let x = 1;\n}\nfn   b( ) : void {}\n",
        "fn a() : void {\n    // fmt: off\n    let x = 1;\n}\nfn b() : void {}\n",
    );
}
