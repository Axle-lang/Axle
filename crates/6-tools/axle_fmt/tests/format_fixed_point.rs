//! Fixed-point cases: inputs whose first format used to differ from their
//! second, each reduced to the smallest source that shows it.
//!
//! The property is `format(format(x)) == format(x)`; `--check` rests on it, and
//! a formatter that breaks it reports a file as unformatted forever.

use axle_fmt::{format_source, FmtConfig};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

/// Format twice, require the same text both times, and return it.
fn fixed_point(src: &str) -> String {
    let once = fmt(src);
    let twice = fmt(&once);
    assert_eq!(twice, once, "the second format moved something:\n{once}");
    once
}

/// The line of `text` holding `needle`.
fn line_with<'a>(text: &'a str, needle: &str) -> &'a str {
    text.lines()
        .find(|l| l.contains(needle))
        .expect("the needle is in the output")
}

#[test]
fn test_trailing_comment_on_a_one_line_loop_stays_on_its_closing_brace() {
    let out = fixed_point(
        "fn f() : void {\n    while (c) { a(); b(); }   // every slot written\n    return;\n}\n",
    );
    assert_eq!(
        line_with(&out, "// every slot written").trim(),
        "} // every slot written"
    );
}

#[test]
fn test_trailing_comment_on_an_expanded_guard_stays_on_its_closing_brace() {
    let out = fixed_point(
        "fn f() : void {\n    if (aLongConditionName(argumentOne) != anotherLongName(argumentTwo)) { return 1; } // why\n    return;\n}\n",
    );
    assert_eq!(line_with(&out, "// why").trim(), "} // why");
}

#[test]
fn test_trailing_comment_on_an_expanded_constructor_stays_on_its_closing_brace() {
    let out = fixed_point(
        "class Holder {\n    constructor(v : i8) { self.tag = v; }   // an assignment\n}\n",
    );
    assert_eq!(
        line_with(&out, "// an assignment").trim(),
        "} // an assignment"
    );
}

#[test]
fn test_comment_on_its_own_line_after_a_block_is_not_pulled_onto_it() {
    let out = fixed_point(
        "fn f() : void {\n    while (c) {\n        a();\n    }\n    // next\n    return;\n}\n",
    );
    assert_eq!(line_with(&out, "// next").trim(), "// next");
}
