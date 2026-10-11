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
    // A blank line separates the field block from the methods, even though
    // the source glued them together.
    let src = "class Point{x:i32 y:i32 fn sum(self):i32{return self.x+self.y;}}\n";
    let out = fmt(src);
    let expected = "class Point {\n    \
        x : i32;\n    \
        y : i32;\n\n    \
        fn sum(self) : i32 {\n        return self.x + self.y;\n    }\n}\n";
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
    // Two statements in the innermost body so the compact single-line `if`
    // rule does not apply — this test is about progressive indentation.
    let src = "fn f() : void { if (a) { if (b) { c = 1; d = 2; } } }\n";
    let out = fmt(src);
    let expected = "fn f() : void {\n    if (a) {\n        if (b) {\n            c = 1;\n            d = 2;\n        }\n    }\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_short_guard_if_stays_on_one_line() {
    // A single-statement `if` with no else, under the width budget, is kept
    // compact; idempotent on a second pass.
    let out = fmt("fn f() : i32 { if (r1 != 30) { exit(101); } return 0; }\n");
    assert!(
        out.contains("    if (r1 != 30) { exit(101); }\n"),
        "short guard stays on one line: {out:?}"
    );
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_if_with_else_never_compacts() {
    // An `else` tail forces the multi-line form even when both arms are tiny.
    let out = fmt("fn f() : void { if (x > 0) { y = 1; } else { y = 2; } }\n");
    assert!(
        out.contains("if (x > 0) {\n"),
        "else keeps the if broken: {out:?}"
    );
}

#[test]
fn test_author_split_if_is_never_collapsed() {
    // The compaction is one-directional: an `if` the author wrote across
    // lines stays split even though it would fit on one line.
    let src =
        "fn f() : i32 {\n    if (data == value) {\n        return 1;\n    }\n    return 0;\n}\n";
    let out = fmt(src);
    assert!(
        out.contains("if (data == value) {\n        return 1;\n    }"),
        "an author's split if stays split: {out:?}"
    );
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
fn test_trailing_line_comment_stays_inline() {
    // A `// note` on a statement's own line must not be hoisted onto its
    // own line above the next statement.
    assert_formats(
        "fn f() : void {\n    let mut a : i32 = 0; // first\n    let mut b : i32 = 1; // second\n}\n",
        "fn f() : void {\n    let mut a : i32 = 0; // first\n    let mut b : i32 = 1; // second\n}\n",
    );
}

/// 0-based column of the first `//` on each comment-bearing line.
fn comment_columns(out: &str) -> Vec<usize> {
    out.lines().filter_map(|l| l.find("//")).collect()
}

#[test]
fn test_trailing_comments_align_within_a_run() {
    // Two adjacent trailing comments of similar width line their `//` up to
    // the wider line's column.
    let src =
        "fn f() : void {\n    let mut a : i32 = 1; // one\n    let bbb : i32 = 22; // two\n}\n";
    let out = fmt(src);
    let cols = comment_columns(&out);
    assert_eq!(cols.len(), 2, "two trailing comments survive:\n{out}");
    assert_eq!(
        cols[0], cols[1],
        "the run's comments align to one column:\n{out}"
    );
    assert_eq!(fmt(&out), out, "alignment is idempotent");
}

#[test]
fn test_trailing_comments_skip_alignment_when_too_ragged() {
    // A short line next to a much longer one would need abusive padding, so
    // each keeps a single leading space instead of aligning.
    let src = "fn f() : void {\n    let mut a : i32 = 1; // one\n    \
               let mut b : i32 = aLongishFunctionCall(alpha, beta, gamma); // two\n}\n";
    let out = fmt(src);
    assert!(
        out.contains("let mut a : i32 = 1; // one"),
        "the short line keeps a single space when the run is too ragged:\n{out}"
    );
    assert_eq!(fmt(&out), out, "no-align case is idempotent");
}

#[test]
fn test_class_blank_line_inserted_between_fields_and_methods() {
    // The author wrote no blank line between the last field and the first
    // method; the formatter inserts one and is idempotent.
    let src = "class C {\n    a : i32;\n    fn m(self) : i32 { return self.a; }\n}\n";
    let out = fmt(src);
    assert!(
        out.contains("    a : i32;\n\n    fn m(self)"),
        "a blank line separates fields from methods: {out:?}"
    );
    assert_eq!(fmt(&out), out, "the inserted blank is idempotent");
}

#[test]
fn test_struct_field_colons_align_within_a_run() {
    // Sibling fields pad their name part so the `:` (and the types after it)
    // line up.
    let src = "struct Pt { x : i32, yy : i32, zzz : i32 }\n";
    let out = fmt(src);
    let cols: Vec<usize> = out.lines().filter_map(|l| l.find(" : ")).collect();
    assert_eq!(cols.len(), 3, "three field colons survive:\n{out}");
    assert!(
        cols.windows(2).all(|w| w[0] == w[1]),
        "field `:` columns align in a run:\n{out}"
    );
    assert_eq!(fmt(&out), out, "field alignment is idempotent");
}

#[test]
fn test_author_parentheses_are_preserved() {
    // `(a >> 1) & b` re-parses to the same tree without the parens, but the
    // formatter must keep the author's grouping rather than strip it.
    assert_formats(
        "fn f(a : i32, b : i32) : i32 { return (a >> 1) & b; }\n",
        "fn f(a : i32, b : i32) : i32 {\n    return (a >> 1) & b;\n}\n",
    );
}

#[test]
fn test_integer_literal_base_is_preserved() {
    // A hex mask must stay hex — re-printing the decoded value would rewrite
    // `0xFF` to `255`.
    assert_formats(
        "fn f() : i64 { return 0xFF; }\n",
        "fn f() : i64 {\n    return 0xFF;\n}\n",
    );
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
