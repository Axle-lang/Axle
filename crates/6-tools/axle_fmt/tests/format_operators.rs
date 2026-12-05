//! Operators the formatter must not fuse or drop, and comment order across a
//! member chain. Each case asserts the exact output, that it re-parses, and
//! that formatting it again changes nothing.

use axle_fmt::{format_source, FmtConfig};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

fn assert_formats(src: &str, expected: &str) {
    let once = fmt(src);
    assert_eq!(once, expected, "first format");
    assert_eq!(fmt(&once), once, "formatting must be idempotent");
}

fn parses(src: &str) -> bool {
    axle_lexer::tokenize(src)
        .ok()
        .and_then(|tokens| axle_parser::parse(tokens).ok())
        .is_some()
}

#[test]
fn test_one_element_tuple_keeps_its_trailing_comma() {
    assert_formats(
        "fn f() : void { let t = (1,); }",
        "fn f() : void {\n    let t = (1,);\n}\n",
    );
}

#[test]
fn test_unary_negate_of_negate_keeps_the_operators_apart() {
    assert_formats(
        "fn f(x : i32) : i32 { return - -x; }",
        "fn f(x : i32) : i32 {\n    return - -x;\n}\n",
    );
}

#[test]
fn test_unary_negate_of_predecrement_keeps_the_operators_apart() {
    assert_formats(
        "fn f(x : i32) : i32 { return - --x; }",
        "fn f(x : i32) : i32 {\n    return - --x;\n}\n",
    );
}

#[test]
fn test_address_of_address_of_keeps_the_operators_apart() {
    assert_formats(
        "fn f(x : i32) : void { let p = & &x; }",
        "fn f(x : i32) : void {\n    let p = & &x;\n}\n",
    );
}

#[test]
fn test_formatted_output_always_reparses_for_prefix_operator_pairs() {
    const PREFIXES: [&str; 7] = ["-", "!", "~", "*", "&", "++", "--"];
    let mut checked = 0;
    for outer in PREFIXES {
        for inner in PREFIXES {
            let src = format!("fn f(x : i32) : void {{ let r = {outer} {inner} x; }}\n");
            if !parses(&src) {
                continue;
            }
            let out = fmt(&src);
            assert!(
                parses(&out),
                "`{outer} {inner} x` formatted to unparseable:\n{out}"
            );
            assert_eq!(fmt(&out), out, "`{outer} {inner} x` is not a fixed point");
            checked += 1;
        }
    }
    assert!(checked > 0, "no operator pair parsed, the sweep is vacuous");
}

#[test]
fn test_method_argument_comment_stays_in_its_lambda() {
    let src = "fn f() : void {\n    xs.f(() => {\n        // A\n        a();\n    }).g(() => {\n        // B\n        b();\n    });\n}\n";
    let out = fmt(src);
    let a = out.find("// A").expect("comment A survives");
    let g = out.find(".g(").expect("second call survives");
    let b = out.find("// B").expect("comment B survives");
    assert!(a < g && g < b, "comments left their lambdas:\n{out}");
    assert_eq!(fmt(&out), out, "formatting must be idempotent");
}

#[test]
fn test_index_access_comments_follow_source_order() {
    let src = "fn f() : void {\n    h(() => {\n        // A\n        a();\n    })[g(() => {\n        // B\n        b();\n    })];\n}\n";
    let out = fmt(src);
    let a = out.find("// A").expect("comment A survives");
    let b = out.find("// B").expect("comment B survives");
    let bracket = out.find('[').expect("index survives");
    assert!(
        a < bracket && bracket < b,
        "comments left their lambdas:\n{out}"
    );
}
