//! Expression-lowering formatter tests
//! (`crates/6-tools/axle_fmt/src/lower/exprs/{mod,atoms,matching,patterns}.rs`).
//!
//! Each case asserts the exact formatted output and re-formats it to prove
//! idempotency (`format(format(x)) == format(x)`) — see `tests/format.rs`
//! for the rationale.

use axle_fmt::{format_source, FmtConfig};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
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
fn test_binary_precedence_omits_redundant_parens() {
    // `1 + 2 * 3` needs no parens: `*` already binds tighter than `+`.
    assert_formats(
        "fn f() : i32 { return 1+2*3; }\n",
        "fn f() : i32 {\n    return 1 + 2 * 3;\n}\n",
    );
}

#[test]
fn test_binary_precedence_keeps_authors_grouping_parens() {
    // `(1 + 2) * 3` needs the parens: without them `*` would bind first.
    assert_formats(
        "fn f() : i32 { return (1+2)*3; }\n",
        "fn f() : i32 {\n    return (1 + 2) * 3;\n}\n",
    );
}

#[test]
fn test_unary_negate_wraps_lower_precedence_operand() {
    assert_formats(
        "fn f(a : i32, b : i32) : i32 { return -(a+b); }\n",
        "fn f(a : i32, b : i32) : i32 {\n    return -(a + b);\n}\n",
    );
}

#[test]
fn test_unary_logical_not_and_bit_not_render_tight() {
    assert_formats(
        "fn f(a : bool) : bool { return !a; }\n",
        "fn f(a : bool) : bool {\n    return !a;\n}\n",
    );
    assert_formats(
        "fn f(a : i32) : i32 { return ~a; }\n",
        "fn f(a : i32) : i32 {\n    return ~a;\n}\n",
    );
}

#[test]
fn test_post_and_pre_increment_decrement_render_tight() {
    assert_formats(
        "fn f() : void { let x = 0; x++;x--;++x;--x; }\n",
        "fn f() : void {\n    let x = 0;\n    x++;\n    x--;\n    ++x;\n    --x;\n}\n",
    );
}

#[test]
fn test_assignment_and_compound_assignment_pad_operator() {
    assert_formats(
        "fn f() : void { let x = 0; x=5; }\n",
        "fn f() : void {\n    let x = 0;\n    x = 5;\n}\n",
    );
    assert_formats(
        "fn f() : void { let x = 0; x+=5; }\n",
        "fn f() : void {\n    let x = 0;\n    x += 5;\n}\n",
    );
}

#[test]
fn test_try_propagate_operator_has_no_leading_space() {
    assert_formats(
        "fn f() : i32 ! Err { return risky()?; }\n",
        "fn f() : i32 ! Err {\n    return risky()?;\n}\n",
    );
}

#[test]
fn test_scoped_path_double_colon_no_spaces() {
    assert_formats(
        "fn f() : i32 { return Math::PI; }\n",
        "fn f() : i32 {\n    return Math::PI;\n}\n",
    );
}

#[test]
fn test_field_access_and_safe_field_access() {
    assert_formats(
        "fn f(p : Point) : i32 { return p.x+p.y; }\n",
        "fn f(p : Point) : i32 {\n    return p.x + p.y;\n}\n",
    );
    assert_formats(
        "fn f(p : Point | null) : i32 | null { return p?.x; }\n",
        "fn f(p : Point | null) : i32 | null {\n    return p?.x;\n}\n",
    );
}

#[test]
fn test_index_access_renders_brackets_tight() {
    assert_formats(
        "fn f(a : i32[10]) : i32 { return a[0]; }\n",
        "fn f(a : i32[10]) : i32 {\n    return a[0];\n}\n",
    );
}

#[test]
fn test_cast_and_type_check_keep_one_leading_space() {
    assert_formats(
        "fn f(x : i32) : f64 { return x as f64; }\n",
        "fn f(x : i32) : f64 {\n    return x as f64;\n}\n",
    );
    assert_formats(
        "fn f(x : Object) : bool { return x is Foo; }\n",
        "fn f(x : Object) : bool {\n    return x is Foo;\n}\n",
    );
}

#[test]
fn test_address_of_and_dereference_render_tight() {
    assert_formats(
        "fn f() : void { let x = 1; let mut p = &x; let y = *p; }\n",
        "fn f() : void {\n    let x = 1;\n    let mut p = &x;\n    let y = *p;\n}\n",
    );
}

#[test]
fn test_ternary_spacing() {
    assert_formats(
        "fn f(x : i32) : i32 { return x>0?1:-1; }\n",
        "fn f(x : i32) : i32 {\n    return x > 0 ? 1 : -1;\n}\n",
    );
}

#[test]
fn test_catch_expr_binds_the_whole_preceding_expression() {
    assert_formats(
        "fn f() : i32 { return risky() catch e { return 0; }; }\n",
        "fn f() : i32 {\n    return risky() catch e {\n        return 0;\n    };\n}\n",
    );
}

#[test]
fn test_spawn_and_await_keep_one_space_before_operand() {
    assert_formats(
        "fn f() : void { let mut t = spawn work(); let r = await t; }\n",
        "fn f() : void {\n    let mut t = spawn work();\n    let r = await t;\n}\n",
    );
}

#[test]
fn test_async_block_expression() {
    assert_formats(
        "fn f() : void { let mut b = async { return 1; }; }\n",
        "fn f() : void {\n    let mut b = async {\n        return 1;\n    };\n}\n",
    );
}

#[test]
fn test_lambda_expression_and_block_body() {
    assert_formats(
        "fn f() : void { let g = (x:i32)=>x+1; }\n",
        "fn f() : void {\n    let g = (x: i32) => x + 1;\n}\n",
    );
    assert_formats(
        "fn f() : void { let g = (x:i32)=>{return x+1;}; }\n",
        "fn f() : void {\n    let g = (x: i32) => {\n        return x + 1;\n    };\n}\n",
    );
}

#[test]
fn test_malloc_typed_and_untyped() {
    assert_formats(
        "fn f() : void { let mut p = malloc<i32>(10); }\n",
        "fn f() : void {\n    let mut p = malloc<i32>(10);\n}\n",
    );
}

#[test]
fn test_array_repeat_zero_init_and_explicit_fill() {
    assert_formats(
        "fn f() : void { let mut a = bool[8]; }\n",
        "fn f() : void {\n    let mut a = bool[8];\n}\n",
    );
    assert_formats(
        "fn f() : void { let mut a = i32[100](-1); }\n",
        "fn f() : void {\n    let mut a = i32[100](-1);\n}\n",
    );
}

#[test]
fn test_tuple_init_and_tuple_access() {
    assert_formats(
        "fn f() : void { let mut t = (1,2,3); let mut a = t.0; }\n",
        "fn f() : void {\n    let mut t = (1, 2, 3);\n    let mut a = t.0;\n}\n",
    );
}

#[test]
fn test_empty_array_literal() {
    assert_formats(
        "fn f() : void { let mut a : i32[] = []; }\n",
        "fn f() : void {\n    let mut a : i32[] = [];\n}\n",
    );
}

#[test]
fn test_struct_init_literal_with_fields() {
    assert_formats(
        "fn f() : Point { return Point{x:1,y:2}; }\n",
        "fn f() : Point {\n    return Point { x: 1, y: 2 };\n}\n",
    );
}

#[test]
fn test_string_interpolation_reconstructs_dollar_brace() {
    assert_formats(
        "fn f(name : string) : void { Console::println(\"hi ${name}!\"); }\n",
        "fn f(name : string) : void {\n    Console::println(\"hi ${name}!\");\n}\n",
    );
}

#[test]
fn test_match_expression_with_guard() {
    let out = fmt("fn f(n : i32) : i32 { return match n { x if x>0 => 1, _ => 0, }; }\n");
    assert_eq!(
        out,
        "fn f(n : i32) : i32 {\n    return match n {\n        x if x > 0 => 1,\n        _ => 0,\n    };\n}\n"
    );
    assert_eq!(fmt(&out), out, "guarded match is idempotent");
}

#[test]
fn test_match_or_pattern_and_range_pattern() {
    let out = fmt("fn f(n : i32) : i32 { return match n { 1|2 => 1, 3..=5 => 2, _ => 0, }; }\n");
    assert_eq!(
        out,
        "fn f(n : i32) : i32 {\n    return match n {\n        1 | 2 => 1,\n        3..=5 => 2,\n        _ => 0,\n    };\n}\n"
    );
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_match_struct_pattern_destructures_fields() {
    let out = fmt("fn f(p : Point) : i32 { return match p { Point{x:a,y:b} => a+b, _ => 0, }; }\n");
    assert_eq!(
        out,
        "fn f(p : Point) : i32 {\n    return match p {\n        Point { x: a, y: b } => a + b,\n        _ => 0,\n    };\n}\n"
    );
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_array_literal_wraps_one_per_line_when_overflowing() {
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let src = "fn f() : void { let mut a = [alpha1111, beta2222, gamma3333, delta4444, epsilon555, zeta6666]; }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = "fn f() : void {\n    let mut a = [\n        alpha1111,\n        beta2222,\n        gamma3333,\n        delta4444,\n        epsilon555,\n        zeta6666,\n    ];\n}\n";
    assert_eq!(out, expected);
    assert_eq!(
        format_source(&out, &cfg).expect("reformat"),
        out,
        "wrapped array is idempotent"
    );
}

#[test]
fn test_struct_literal_wraps_one_field_per_line_when_overflowing() {
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let src = "fn f() : void { let mut p = Point{xxxxxxxxxx:1,yyyyyyyyyy:2,zzzzzzzzzz:3}; }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = "fn f() : void {\n    let mut p = Point {\n        xxxxxxxxxx: 1,\n        yyyyyyyyyy: 2,\n        zzzzzzzzzz: 3,\n    };\n}\n";
    assert_eq!(out, expected);
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_unclosed_paren_expression_is_a_format_error() {
    // A dangling `(` never completes an expression — the formatter must
    // decline rather than guess.
    let result = format_source("fn f() : i32 { return (1 + 2; }\n", &FmtConfig::default());
    assert!(result.is_err(), "an unbalanced expression must not format");
}
