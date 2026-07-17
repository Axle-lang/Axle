//! Declaration / aggregate-type formatter tests
//! (`crates/axle_fmt/src/lower/{decls,aggregates,types}.rs`).
//!
//! Each case asserts the exact formatted output and re-formats it to prove
//! idempotency (`format(format(x)) == format(x)`) — see `tests/format.rs`
//! for the rationale.

use axle_fmt::{format_source, FmtConfig, FmtOverrides};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

fn assert_formats(src: &str, expected: &str) {
    let once = fmt(src);
    assert_eq!(once, expected, "first format");
    let twice = fmt(&once);
    assert_eq!(twice, once, "formatting must be idempotent");
}

#[test]
fn test_function_with_generic_param_bound_and_throws_clause() {
    let src = "exception E {}\nfn f<T:Comparable>(x:T):T!E{return x;}\n";
    let out = fmt(src);
    let expected =
        "exception E {}\nfn f<T : Comparable>(x : T) : T ! E {\n    return x;\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out, "generic + throws signature is idempotent");
}

#[test]
fn test_variable_decl_const_and_shared_modifiers_precede_let() {
    assert_formats(
        "fn f() : void { const shared x:i32=1; }\n",
        "fn f() : void {\n    const shared x : i32 = 1;\n}\n",
    );
}

#[test]
fn test_plain_let_gets_no_extra_modifier_keyword() {
    assert_formats(
        "fn f() : void { let x:i32=1; }\n",
        "fn f() : void {\n    let x : i32 = 1;\n}\n",
    );
}

#[test]
fn test_class_constructor_and_destructor_lay_out_with_field_blank() {
    let src = "class Res {\n    handle: i32;\n    constructor(h: i32) {\n        self.handle = h;\n    }\n    drop() {\n        Console::println(\"dropped\");\n    }\n}\n";
    let out = fmt(src);
    let expected = "class Res {\n    handle : i32;\n\n    constructor(h : i32) {\n        self.handle = h;\n    }\n    drop() {\n        Console::println(\"dropped\");\n    }\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out, "ctor/dtor layout is idempotent");
}

#[test]
fn test_enum_with_explicit_discriminants() {
    let out = fmt("enum Color:i32{Red=1,Green=2,Blue=3,}\n");
    let expected = "enum Color : i32 {\n    Red = 1,\n    Green = 2,\n    Blue = 3,\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_enum_variant_with_tuple_fields() {
    let out = fmt("enum Shape{Circle(f64),Rect(f64,f64),}\n");
    let expected = "enum Shape {\n    Circle(f64),\n    Rect(f64, f64),\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_use_declaration_with_grouped_and_aliased_items() {
    assert_formats(
        "use std::{io,net as n};\n",
        "use std::{io, net as n};\n",
    );
}

#[test]
fn test_type_alias_declaration() {
    assert_formats("type IntList=i32[];\n", "type IntList = i32[];\n");
}

#[test]
fn test_annotation_with_named_argument() {
    assert_formats(
        "@Retry(times=3)\nfn f() : void {}\n",
        "@Retry(times=3)\nfn f() : void {}\n",
    );
}

#[test]
fn test_trait_declaration_is_reemitted_verbatim() {
    // Traits are not yet reconstructed from the AST (their `impl Self`
    // table isn't rebuilt), so the formatter round-trips the source slice
    // unchanged rather than reformatting it.
    let src = "trait Shape {\n    fn area(self) : f64;\n}\n";
    assert_formats(src, src);
}

#[test]
fn test_derive_annotated_class_is_reemitted_verbatim() {
    // `@derive` classes are re-emitted verbatim: the parser already
    // expands the derive into in-place methods, so reconstructing the AST
    // would duplicate them on the next compile.
    let src = "@derive(Eq)\nclass Foo { x : i32; }\n";
    assert_formats(src, src);
}

#[test]
fn test_task_future_and_range_generic_types_render_with_surface_spelling() {
    let out = fmt("fn f():Task<i32>{return spawn g();}\nfn h():Range<i32>{return 0..10;}\n");
    let expected = "fn f() : Task<i32> {\n    return spawn g();\n}\nfn h() : Range<i32> {\n    return 0..10;\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_nullable_type_uses_pipe_null_spelling() {
    assert_formats(
        "fn f(x:i32|null) : void {}\n",
        "fn f(x : i32 | null) : void {}\n",
    );
}

#[test]
fn test_struct_literal_field_run_alignment_via_overrides_indent_width() {
    // A project-level override reaches every construct through the shared
    // `FmtConfig`, not just the one the default-config tests exercise —
    // here it changes indentation on a class body.
    let cfg = FmtConfig::from_overrides(&FmtOverrides {
        indent_width: Some(2),
        ..Default::default()
    });
    let out = format_source("class C { a : i32; }\n", &cfg).expect("format");
    assert_eq!(out, "class C {\n  a : i32;\n}\n");
}

#[test]
fn test_trailing_comma_override_off_drops_comma_on_wrapped_list() {
    let cfg = FmtConfig::from_overrides(&FmtOverrides {
        max_line_width: Some(40),
        trailing_comma: Some(false),
        ..Default::default()
    });
    let src = "fn f() : void { let a = [alpha1111, beta2222, gamma3333, delta4444, epsilon555, zeta6666]; }\n";
    let out = format_source(src, &cfg).expect("format");
    assert!(
        out.contains("zeta6666\n"),
        "no trailing comma after the last element when the override disables it:\n{out}"
    );
    assert!(
        !out.contains("zeta6666,\n"),
        "override must suppress the trailing comma:\n{out}"
    );
}

#[test]
fn test_unknown_derive_trait_is_a_format_error() {
    // `@derive` only accepts a fixed set of derivable traits; the parser
    // rejects the rest, and the formatter must not paper over that by
    // emitting anything.
    let result = format_source(
        "@derive(Debug)\nclass Foo { x : i32; }\n",
        &FmtConfig::default(),
    );
    assert!(
        result.is_err(),
        "an undrivable trait must not format: {:?}",
        result
    );
}
