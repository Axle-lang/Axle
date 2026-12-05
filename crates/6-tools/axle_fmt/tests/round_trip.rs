//! The formatter's output must re-parse — the property idempotency does not
//! give you.
//!
//! `format(format(x)) == format(x)` holds for an output the parser rejects:
//! the second call never gets to compare. That is how `types.rs` shipped a
//! function type spelled `fn(A, B): R`, which the grammar has never accepted,
//! and `axle fmt` on a file carrying one left it uncompilable.
//!
//! So each construct of `lower/decls/types.rs` gets a real source, formatted and
//! then fed back through the parser.

use axle_fmt::{format_source, FmtConfig};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

/// Format, re-parse, and require the re-parse to agree with the first pass.
fn assert_round_trips(src: &str) {
    let once = fmt(src);
    let twice = format_source(&once, &FmtConfig::default())
        .unwrap_or_else(|e| panic!("formatted output must re-parse\n---\n{once}---\n{e:?}"));
    assert_eq!(twice, once, "re-parsed output must be stable");
}

/// One class field per type construct `lower/decls/types.rs` renders.
fn field(ty: &str) -> String {
    format!("class Holder {{\n    pub slot : {ty};\n}}\n")
}

#[test]
fn test_extern_function_type_field_round_trips() {
    assert_round_trips(&field("extern \"C\" (ptr, u32, u64, i64) => i64"));
}

#[test]
fn test_plain_function_type_field_round_trips() {
    assert_round_trips(&field("(i32, string) => bool"));
}

#[test]
fn test_nullary_function_type_field_round_trips() {
    assert_round_trips(&field("() => void"));
}

#[test]
fn test_every_type_construct_round_trips() {
    for ty in [
        "i8",
        "u64",
        "f64",
        "bool",
        "char",
        "string",
        "ptr",
        "ptr<i32>",
        "i32[]",
        "i32[4]",
        "i32 | null",
        "(i32, f64)",
        "(w : i32, h : i32)",
        "Future<i32>",
        "Future<string>",
        "Range<i64>",
        "i32x4",
        "(i32) => i32",
        "extern \"C\" (ptr) => void",
    ] {
        assert_round_trips(&field(ty));
    }
}

/// The property `function_type` relies on: the grammar has no type-position
/// spelling for either flag, so a parsed type never carries one and the
/// renderer has nothing to drop. If a spelling is added, this goes red and
/// `lower/decls/types.rs` is where it must be taught.
#[test]
fn test_the_grammar_has_no_async_or_variadic_function_type() {
    for ty in ["async (i32) => i32", "(i32, ...) => i32"] {
        assert!(
            format_source(&field(ty), &FmtConfig::default()).is_err(),
            "the grammar accepted `{ty}` in type position — teach the renderer"
        );
    }
}
