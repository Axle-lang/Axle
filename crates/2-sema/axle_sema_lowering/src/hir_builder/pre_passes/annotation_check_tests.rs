//! Unit tests of the `annotation_check` module.

use super::*;
use crate::error::ErrorCode;

fn parse(source: &str) -> Program {
    let tokens = axle_lexer::tokenize(source).expect("lex");
    axle_parser::parse(tokens).expect("parse")
}

#[test]
fn test_check_refuses_an_unknown_top_level_annotation() {
    let ast = parse("@fastmath\nfn f() : i32 { return 1; }\n");
    let errors = check(&ast, Vocabulary::program());
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, ErrorCode::E0011);
    assert!(errors[0].message.contains("fastmath"));
}

/// The parser copies a block's annotations onto every member, so one
/// misspelling on a three-member block is met three times and reported once.
#[test]
fn test_check_reports_a_block_annotation_once_for_all_its_members() {
    let ast = parse(
        "@fastmath extern \"C\" from \"k\" {\n\
             \x20   fn a() : i32;\n\
             \x20   fn b() : i32;\n\
             \x20   fn c() : i32;\n\
             }\n",
    );
    let errors = check(&ast, Vocabulary::program());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, ErrorCode::E0011);
}

/// A member's `@target` narrows its block's: two sites, each written once.
#[test]
fn test_check_accepts_a_member_target_beside_its_block_target() {
    let ast = parse(
        "@target(os = windows) extern \"C\" from \"k\" {\n\
             \x20   @target(arch = x86_64) fn a() : i32;\n\
             \x20   fn b() : i32;\n\
             }\n",
    );
    let errors = check(&ast, Vocabulary::program());
    assert!(errors.is_empty(), "{errors:?}");
}

/// A member still writes its own `@target` once.
#[test]
fn test_check_refuses_a_member_target_written_twice() {
    let ast = parse(
        "@target(os = windows) extern \"C\" from \"k\" {\n\
             \x20   @target(arch = x86_64) @target(arch = aarch64) fn a() : i32;\n\
             }\n",
    );
    let errors = check(&ast, Vocabulary::program());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, ErrorCode::E0001);
}

/// A binding names one declaration; on a block it would name every member
/// alike, so it is refused there — once, however many members.
#[test]
fn test_check_refuses_a_binding_on_an_extern_block() {
    let link = "@link(symbol = \"one\") extern \"C\" from \"k\" {\n\
                    \x20   fn a() : i32;\n\
                    \x20   fn b() : i32;\n\
                    }\n";
    let errors = check(&parse(link), Vocabulary::program());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, ErrorCode::E0012);

    let wait = "@wait(parks) extern \"C\" from \"k\" {\n\
                    \x20   fn a() : i32;\n\
                    }\n";
    let errors = check(&parse(wait), Vocabulary::stdlib());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, ErrorCode::E0012);
}

#[test]
fn test_check_accepts_a_binding_on_a_block_member() {
    let ast = parse(
        "extern \"C\" from \"k\" {\n\
             \x20   @link(symbol = \"one\") fn a() : i32;\n\
             }\n",
    );
    let errors = check(&ast, Vocabulary::program());
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn test_check_refuses_an_unknown_field_annotation() {
    let ast = parse(
        "class Point {\n\
             \x20   @packd\n    x : i32,\n\
             \x20   constructor(x : i32) { self.x = x; }\n\
             }\n",
    );
    let errors = check(&ast, Vocabulary::program());
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, ErrorCode::E0011);
}

#[test]
fn test_check_refuses_an_unknown_when_block_method_annotation() {
    let ast = parse(
        "class Vec<T> {\n\
             \x20   constructor() {}\n\
             \x20   when T is Ord {\n\
             \x20     @fastt\n      fn sort(self) { return; }\n\
             \x20   }\n\
             }\n",
    );
    let errors = check(&ast, Vocabulary::program());
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, ErrorCode::E0011);
}

#[test]
fn test_check_refuses_an_unknown_method_annotation() {
    let ast = parse(
        "class C {\n\
             \x20   constructor() {}\n\
             \x20   @strictt\n    fn m(self) : i32 { return 1; }\n\
             }\n",
    );
    let errors = check(&ast, Vocabulary::program());
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, ErrorCode::E0011);
}

/// `@derive` included, though the parser has already spent it.
#[test]
fn test_check_accepts_every_known_annotation() {
    let ast = parse(
            "@derive(Eq)\nclass Point { x : i32, constructor(x : i32) { self.x = x; } }\n\
             @float(fast)\nfn a() : f64 { return 1.0; }\n\
             @heat(cold)\nfn b() : f64 { return 1.0; }\n\
             @target(os = linux)\nfn c() : i32 { return 1; }\n\
             class Map { constructor() {} @upsert(\"lookup\") fn d(self, k : i32) : i32 { return k; } }\n\
             @link(symbol = \"getpid\")\nextern \"C\" fn e() : i32;\n\
             @layout(packed)\nextern \"C\" class Raw { x : i32, constructor(x : i32) { self.x = x; } }\n",
        );
    assert!(check(&ast, Vocabulary::program()).is_empty());
}

/// A native method is held to what any method is: every annotation a
/// method takes, a native one takes too — `@target` above all, which
/// `target_filter` acts on for every method.
#[test]
fn test_check_accepts_method_annotations_on_a_native_method() {
    let ast = parse(
        "class C {\n\
             \x20   constructor() {}\n\
             \x20   @float(fast)\n\
             \x20   @heat(cold)\n\
             \x20   @upsert(\"lookup\")\n\
             \x20   @target(os = linux)\n\
             \x20   extern \"C\" fn m(self) : i32;\n\
             }\n",
    );
    let errors = check(&ast, Vocabulary::program());
    assert!(errors.is_empty(), "{errors:?}");
}

/// The hint must come from the suggestion, not the vocabulary list.
#[test]
fn test_check_suggests_the_closest_known_name() {
    let ast = parse("@floatt\nfn f() : i32 { return 1; }\n");
    let errors = check(&ast, Vocabulary::program());
    assert_eq!(errors.len(), 1);
    assert!(errors[0]
        .hint
        .as_deref()
        .is_some_and(|h| h.starts_with("did you mean `@float`")));
}

/// An axis value written as a name of its own is refused, and answered
/// with the axis form that says it.
#[test]
fn test_check_refuses_an_axis_value_as_a_name_and_suggests_the_axis() {
    let ast = parse("@fast\nfn f() : f64 { return 1.0; }\n");
    let errors = check(&ast, Vocabulary::program());
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, ErrorCode::E0011);
    assert!(errors[0]
        .hint
        .as_deref()
        .is_some_and(|h| h.starts_with("did you mean `@float(fast)`")));
}

/// A known annotation where nothing reads it is refused as E0012, one per
/// kind of site: a declaration of the wrong kind, a method, a field.
#[test]
fn test_check_refuses_an_annotation_off_its_sites() {
    for source in [
        "@layout(packed)\nfn f() : i32 { return 1; }\n",
        "@float(fast)\nclass C { constructor() {} }\n",
        "@derive(Eq)\nfn f() : i32 { return 1; }\n",
        "@upsert(\"lookup\")\nfn f(k : i32) : i32 { return k; }\n",
        "class C {\n\
             \x20   constructor() {}\n\
             \x20   @link(symbol = \"m\")\n    fn m(self) : i32 { return 1; }\n\
             }\n",
        "class C {\n\
             \x20   @heat(cold)\n    x : i32,\n\
             \x20   constructor(x : i32) { self.x = x; }\n\
             }\n",
        "class C {\n\
             \x20   @target(os = linux)\n    x : i32,\n\
             \x20   constructor(x : i32) { self.x = x; }\n\
             }\n",
    ] {
        let errors = check(&parse(source), Vocabulary::program());
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0012, "{source}");
    }
}

/// The value half, reported by the same walk: an axis word it lacks is
/// E0011, two different words E0001, a field it lacks E0011, a second
/// `@target` E0001.
#[test]
fn test_check_reports_malformed_values_once() {
    let cases = [
        (
            "@float(strcit)\nfn f() : f64 { return 1.0; }\n",
            ErrorCode::E0011,
        ),
        (
            "@float(fast)\n@float(strict)\nfn f() : f64 { return 1.0; }\n",
            ErrorCode::E0001,
        ),
        (
            "@link(symbl = \"getpid\")\nextern \"C\" fn f() : i32;\n",
            ErrorCode::E0011,
        ),
        (
            "@target(os = linux)\n@target(arch = x86_64)\nfn f() : i32 { return 1; }\n",
            ErrorCode::E0001,
        ),
    ];
    for (source, code) in cases {
        let errors = check(&parse(source), Vocabulary::program());
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert_eq!(errors[0].code, code, "{source}");
    }
}

/// `@wait` states a fact about the Rust behind a native, which only the
/// stdlib ships: to a program the name is unknown, E0011 like a typo,
/// whichever declaration it sits on.
#[test]
fn test_check_refuses_wait_in_a_program_as_unknown() {
    for source in [
        "@wait(parks)\nfn f() : i32 { return 1; }\n",
        "@wait(parks)\nextern \"C\" fn g() : i32;\n",
        "class C {\n\
             \x20   constructor() {}\n\
             \x20   @wait(parks)\n\
             \x20   extern \"C\" fn m(self) : void;\n\
             }\n",
    ] {
        let errors = check(&parse(source), Vocabulary::program());
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0011, "{source}");
        assert!(
            !errors[0].hint.as_deref().unwrap_or("").contains("@wait"),
            "the hint lists what a program may write: {:?}",
            errors[0].hint
        );
    }
}

/// A body's waits are read off the calls it makes, so `@wait` on one is
/// known and misplaced: E0012, on a function and on a method alike.
#[test]
fn test_check_refuses_wait_on_a_body_in_the_stdlib_as_misplaced() {
    for source in [
        "@wait(parks)\nfn f() : i32 { return 1; }\n",
        "class C {\n\
             \x20   constructor() {}\n\
             \x20   @wait(parks)\n\
             \x20   fn m(self) : i32 { return 1; }\n\
             }\n",
    ] {
        let errors = check(&parse(source), Vocabulary::stdlib());
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0012, "{source}");
    }
}

#[test]
fn test_check_accepts_wait_on_a_stdlib_native_function_and_method() {
    let ast = parse(
        "@wait(parks)\nextern \"C\" fn g() : i32;\n\
             class C {\n\
             \x20   constructor() {}\n\
             \x20   @wait(parks)\n\
             \x20   extern \"C\" fn m(self) : void;\n\
             }\n",
    );
    let errors = check(&ast, Vocabulary::stdlib());
    assert!(errors.is_empty(), "{errors:?}");
}

/// The stdlib's vocabulary is the program's plus its own, so everything a
/// program is refused for, the stdlib is refused for too.
#[test]
fn test_check_stdlib_still_refuses_what_a_program_is_refused() {
    let ast = parse(
        "@wait(sleeps)\nextern \"C\" fn f() : i32;\n\
             @fastmath\nfn h() : i32 { return 1; }\n",
    );
    let errors = check(&ast, Vocabulary::stdlib());
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors.iter().all(|e| e.code == ErrorCode::E0011));
}
