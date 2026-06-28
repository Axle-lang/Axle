//! End-to-end formatter tests over representative source snippets.
//!
//! Each case asserts the formatted output and re-formats that output to
//! prove idempotency (`format(format(x)) == format(x)`) — the property
//! that makes a formatter safe to run on every save.

use axle_fmt::{format_source, FmtConfig, FmtOverrides};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

fn fmt_with(src: &str, cfg: &FmtConfig) -> String {
    format_source(src, cfg).expect("source should format")
}

/// Assert the snippet formats to `expected` and that re-formatting is a
/// no-op.
fn assert_formats(src: &str, expected: &str) {
    let once = fmt(src);
    assert_eq!(once, expected, "first format");
    let twice = fmt(&once);
    assert_eq!(twice, once, "formatting must be idempotent");
}

#[test]
fn test_function_with_params_is_normalised() {
    assert_formats(
        "fn add(a : i32,b : i32):i32{return a+b;}\n",
        "fn add(a : i32, b : i32) : i32 {\n    return a + b;\n}\n",
    );
}

#[test]
fn test_class_with_field_and_method_lays_out() {
    let src = "class Point{x:i32 y:i32 fn sum():i32{return this.x+this.y;}}\n";
    let out = fmt(src);
    let expected = "class Point {\n    \
        x : i32;\n    \
        y : i32;\n    \
        fn sum() : i32 {\n        return this.x + this.y;\n    }\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out, "class formatting is idempotent");
}

#[test]
fn test_if_and_while_keep_brace_on_same_line_by_default() {
    let src =
        "fn f() : void { if (x > 0) { y = 1; } else { y = 2; } while (y < 10) { y = y + 1; } }\n";
    let out = fmt(src);
    assert!(out.contains("if (x > 0) {"), "brace stays on the if line");
    assert!(out.contains("} else {"), "else joins the closing brace");
    assert!(out.contains("while (y < 10) {"));
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_match_expression_lays_out_arms() {
    let src = "fn f(n : i32) : i32 { return match n { 0 => 1, _ => 2, }; }\n";
    let out = fmt(src);
    assert!(out.contains("match n {"));
    assert!(out.contains("0 => 1,"));
    assert!(out.contains("_ => 2,"));
    assert_eq!(fmt(&out), out, "match formatting is idempotent");
}

#[test]
fn test_long_call_wraps_at_max_line_width() {
    let src = "fn f() : void { compute(alpha, beta, gamma, delta, epsilon, zeta, eta, theta); }\n";
    let narrow = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let out = fmt_with(src, &narrow);
    // The argument list overflows 40 columns, so it breaks one-per-line.
    assert!(
        out.contains("compute(\n"),
        "an overflowing call must break its argument list:\n{out}"
    );
    assert!(
        out.contains("        alpha,"),
        "args are indented one-per-line"
    );
    // No trailing comma: the call grammar rejects one.
    assert!(
        out.contains("        theta\n"),
        "last arg has no trailing comma"
    );
    assert_eq!(fmt_with(&out, &narrow), out, "wrapped call is idempotent");
}

#[test]
fn test_nested_blocks_indent_progressively() {
    let src = "fn f() : void { if (a) { if (b) { c = 1; } } }\n";
    let out = fmt(src);
    let expected = "fn f() : void {\n    if (a) {\n        if (b) {\n            c = 1;\n        }\n    }\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_leading_comment_is_preserved() {
    let src = "// a greeting\nfn main() : void {\n    Console::println(\"hi\");\n}\n";
    let out = fmt(src);
    assert!(
        out.contains("// a greeting"),
        "leading comment survives a format"
    );
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_unparseable_source_is_an_error() {
    let result = format_source("fn ( {", &FmtConfig::default());
    assert!(
        result.is_err(),
        "the formatter declines to rewrite broken source"
    );
}

#[test]
fn test_overrides_change_indent_width() {
    let cfg = FmtConfig::from_overrides(&FmtOverrides {
        indent_width: Some(2),
        ..Default::default()
    });
    let out = fmt_with("fn f() : void { x = 1; }\n", &cfg);
    assert_eq!(out, "fn f() : void {\n  x = 1;\n}\n");
}
