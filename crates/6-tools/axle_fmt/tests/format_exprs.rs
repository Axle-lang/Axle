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
        "fn f() : void { let x = 1; var p = &x; let y = *p; }\n",
        "fn f() : void {\n    let x = 1;\n    var p = &x;\n    let y = *p;\n}\n",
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
        "fn f() : void { var t = spawn work(); let r = await t; }\n",
        "fn f() : void {\n    var t = spawn work();\n    let r = await t;\n}\n",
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
fn test_array_repeat_zero_init_and_explicit_fill() {
    assert_formats(
        "fn f() : void { var a = bool[8]; }\n",
        "fn f() : void {\n    var a = bool[8];\n}\n",
    );
    assert_formats(
        "fn f() : void { var a = i32[100](-1); }\n",
        "fn f() : void {\n    var a = i32[100](-1);\n}\n",
    );
}

#[test]
fn test_tuple_init_and_tuple_access() {
    assert_formats(
        "fn f() : void { var t = (1,2,3); var a = t.0; }\n",
        "fn f() : void {\n    var t = (1, 2, 3);\n    var a = t.0;\n}\n",
    );
}

#[test]
fn test_empty_array_literal() {
    assert_formats(
        "fn f() : void { var a : i32[] = []; }\n",
        "fn f() : void {\n    var a : i32[] = [];\n}\n",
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

/// The code of a hole is written as anywhere else, so the quotes around it are
/// the ones it does not use.
#[test]
fn test_string_interpolation_holding_a_string_takes_backticks() {
    let formatted = "fn f() : string {\n    return `a \\` \"${g(\"x\\n\")}\"`;\n}\n";
    assert_formats(formatted, formatted);
    assert_formats(
        "fn f() : string { return \"a ` \\\"${g(\\\"x\\n\\\")}\\\"\"; }\n",
        formatted,
    );
}

#[test]
fn test_a_dollar_that_opens_no_hole_stays_escaped() {
    assert_formats(
        "fn f() : string { return `\\${x} ${y}`; }\n",
        "fn f() : string {\n    return \"\\${x} ${y}\";\n}\n",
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
    let src = "fn f() : void { var a = [alpha1111, beta2222, gamma3333, delta4444, epsilon555, zeta6666]; }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = "fn f() : void {\n    var a = [\n        alpha1111,\n        beta2222,\n        gamma3333,\n        delta4444,\n        epsilon555,\n        zeta6666,\n    ];\n}\n";
    assert_eq!(out, expected);
    assert_eq!(
        format_source(&out, &cfg).expect("reformat"),
        out,
        "wrapped array is idempotent"
    );
}

/// A long run of numbers is data: it fills its lines instead of standing one
/// per line, and a run the formatter once exploded does not stay exploded.
#[test]
fn test_numeric_array_fills_its_lines() {
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let stacked = "fn f() : i32[] {
    return [
        119734787,
        65536,
        524299,
        86,
        0,
        -131089,
        1,
        393227,
        1,
        1280527431,
    ];
}
";
    let out = format_source(stacked, &cfg).expect("format");
    let expected = "fn f() : i32[] {
    return [
        119734787, 65536, 524299, 86, 0,
        -131089, 1, 393227, 1,
        1280527431,
    ];
}
";
    assert_eq!(out, expected);
    assert_eq!(
        format_source(&out, &cfg).expect("reformat"),
        out,
        "a filled array is idempotent"
    );
}

/// The rule is about numbers: a list of anything else keeps one entry per line.
#[test]
fn test_array_of_names_still_stacks_when_the_author_stacked_it() {
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let src = "fn f() : void {
    let a = [
        x,
        y,
    ];
}
";
    assert_eq!(format_source(src, &cfg).expect("format"), src);
}

#[test]
fn test_struct_literal_wraps_one_field_per_line_when_overflowing() {
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let src = "fn f() : void { var p = Point{xxxxxxxxxx:1,yyyyyyyyyy:2,zzzzzzzzzz:3}; }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = "fn f() : void {\n    var p = Point {\n        xxxxxxxxxx: 1,\n        yyyyyyyyyy: 2,\n        zzzzzzzzzz: 3,\n    };\n}\n";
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

#[test]
fn test_method_chain_that_fits_stays_glued() {
    // Width is the only trigger: a chain inside the page keeps the shape
    // its author wrote, however many links it has.
    assert_formats(
        "fn f(atlas : Atlas) : i32 { return atlas.load(\"tiles\").at(3, 7).sample(uv); }\n",
        "fn f(atlas : Atlas) : i32 {\n    return atlas.load(\"tiles\").at(3, 7).sample(uv);\n}\n",
    );
}

#[test]
fn test_method_chain_that_overflows_breaks_one_call_per_line() {
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let src = "fn f(ft : Freetype) : void { ft.new_face(font_path, 0).set_pixel_sizes(0, 16).load_glyph(code); }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = "fn f(ft : Freetype) : void {\n    ft\n        .new_face(font_path, 0)\n        .set_pixel_sizes(0, 16)\n        .load_glyph(code);\n}\n";
    assert_eq!(out, expected, "first format");
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_safe_chain_breaks_with_question_dots_leading() {
    let cfg = FmtConfig {
        max_line_width: 30,
        ..Default::default()
    };
    let src = "fn f(p : Page | null) : void { p?.fetch(url)?.parse()?.render(); }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = "fn f(p : Page | null) : void {\n    p\n        ?.fetch(url)\n        ?.parse()\n        ?.render();\n}\n";
    assert_eq!(out, expected, "first format");
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_field_and_index_links_stay_glued() {
    // Only a call can open a line: `g.viewport.origin.cells[i]` has no break
    // of its own, and splitting it reads as damage. The line runs long
    // because no break exists — the renderer never invents one.
    let cfg = FmtConfig {
        max_line_width: 30,
        ..Default::default()
    };
    let src = "fn f(g : Grid) : void { g.viewport.origin.cells[i] = 0; }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = "fn f(g : Grid) : void {\n    g.viewport.origin.cells[i] = 0;\n}\n";
    assert_eq!(out, expected, "first format");
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_a_single_call_chain_stays_glued_and_breaks_its_arguments() {
    // One call is not a chain to break: the argument list is the better
    // place to pay, so the receiver and the call stay on one line.
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let src = "fn f(s : Session) : bool { return s.env.scene.isSolid(111, 222, 333); }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = concat!(
        "fn f(s : Session) : bool {\n",
        "    return s.env.scene.isSolid(\n",
        "        111,\n",
        "        222,\n",
        "        333\n",
        "    );\n",
        "}\n"
    );
    assert_eq!(out, expected, "first format");
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_a_sole_literal_argument_opens_through_a_single_call_chain() {
    // `.push(` stays attached and the literal opens its fields.
    let cfg = FmtConfig::default();
    let src = "class Binds {\n    pub fn bindAxis(mut self, a : i32) : void {\n        self.binds.push(ActionBinding { action: a, kind: BIND_AXIS, a: axis, b: 0, scale: scale, dead: dead });\n    }\n}\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = concat!(
        "class Binds {\n",
        "    pub fn bindAxis(mut self, a : i32) : void {\n",
        "        self.binds.push(ActionBinding {\n",
        "            action: a,\n",
        "            kind: BIND_AXIS,\n",
        "            a: axis,\n",
        "            b: 0,\n",
        "            scale: scale,\n",
        "            dead: dead,\n",
        "        });\n",
        "    }\n",
        "}\n"
    );
    assert_eq!(out, expected, "first format");
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_a_long_operator_chain_breaks_before_the_operator() {
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let src =
        "fn f(a : bool, b : bool, c : bool) : bool { return (a && b) || (b && c) || (a && c); }\n";
    let out = format_source(src, &cfg).expect("format");
    for line in out.lines() {
        assert!(
            line.chars().count() <= 40,
            "a break exists for this expression, so no line may overflow: {line:?} in\n{out}"
        );
    }
    assert!(
        out.lines().any(|l| l.trim_start().starts_with("|| ")),
        "the operator leads its continuation line, got:\n{out}"
    );
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_a_sole_struct_literal_argument_is_hugged() {
    // `f(Vec3 { … })` breaks the literal's fields and keeps the parentheses
    // against it; breaking the call's list instead reads as a block argument.
    let cfg = FmtConfig {
        max_line_width: 30,
        ..Default::default()
    };
    let src = "fn f() : void { g(Vec3 { x: 111, y: 222, z: 333 }); }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected =
        "fn f() : void {\n    g(Vec3 {\n        x: 111,\n        y: 222,\n        z: 333,\n    });\n}\n";
    assert_eq!(out, expected, "first format");
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_chain_never_breaks_inside_interpolation() {
    // The `${…}` hole is a token: whatever the width, a break there would
    // edit the literal. A chain of calls is the shape that would break (two
    // links past the width), and the hole's line overflows rather than edit it.
    let cfg = FmtConfig {
        max_line_width: 30,
        ..Default::default()
    };
    let src = "fn f(a : Agent) : string { return \"at ${a.name().trim().upper()}\"; }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = "fn f(a : Agent) : string {\n    return \"at ${a.name().trim().upper()}\";\n}\n";
    assert_eq!(out, expected, "first format");
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_a_trailing_literal_argument_is_hugged_past_its_prefix() {
    // `handleEvent(g, Event {` stays on one line: the earlier arguments keep
    // their place and the literal opens its fields.
    let src = "fn f(g : G) : void { handleEvent(g, Event { kind: EventKind::MouseButtonDown, timestamp: 0, button: MouseButton::Left, x: at.x, y: at.y }); }\n";
    let out = format_source(src, &FmtConfig::default()).expect("format");
    let expected = concat!(
        "fn f(g : G) : void {\n",
        "    handleEvent(g, Event {\n",
        "        kind: EventKind::MouseButtonDown,\n",
        "        timestamp: 0,\n",
        "        button: MouseButton::Left,\n",
        "        x: at.x,\n",
        "        y: at.y,\n",
        "    });\n",
        "}\n"
    );
    assert_eq!(out, expected, "first format");
    assert_eq!(
        format_source(&out, &FmtConfig::default()).expect("reformat"),
        out
    );
}

#[test]
fn test_an_authored_multiline_literal_stays_multiline() {
    // The literal fits on one line at this width, but the author stacked it:
    // a table the author chose is not the formatter's to flatten.
    let cfg = FmtConfig {
        max_line_width: 120,
        ..Default::default()
    };
    let src =
        "fn f() : T {\n    return T {\n        a: 1,\n        b: 2,\n        c: 3,\n    };\n}\n";
    assert_eq!(format_source(src, &cfg).expect("format"), src);
}

#[test]
fn test_an_authored_multiline_array_stays_multiline() {
    let cfg = FmtConfig {
        max_line_width: 120,
        ..Default::default()
    };
    let src = "fn f() : void {\n    var a = [\n        alpha1111,\n        beta2222,\n    ];\n}\n";
    assert_eq!(format_source(src, &cfg).expect("format"), src);
}

#[test]
fn test_a_float_literal_keeps_the_author_s_exponent() {
    // Printing the `f64` would expand `1.0e30` into thirty-one digits; the
    // literal is read back from the source instead.
    assert_formats(
        "fn f() : f64 { return 1.0e30; }\n",
        "fn f() : f64 {\n    return 1.0e30;\n}\n",
    );
    assert_formats(
        "fn f() : f64 { return -1.0e30; }\n",
        "fn f() : f64 {\n    return -1.0e30;\n}\n",
    );
}

#[test]
fn test_a_lone_long_argument_is_not_paren_broken() {
    // Nothing inside a lone string can break, so `f(` / `"…"` / `)` buys
    // nothing: the call stays on one line and runs long.
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let src = "fn f() : void { log(\"a long message that cannot be broken anywhere\"); }\n";
    let out = format_source(src, &cfg).expect("format");
    let expected =
        "fn f() : void {\n    log(\"a long message that cannot be broken anywhere\");\n}\n";
    assert_eq!(out, expected, "first format");
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

#[test]
fn test_a_one_argument_list_joins_even_when_written_broken() {
    // A single argument has nothing to line up with: keeping the author's
    // break would keep a break the formatter wrote itself, for good.
    assert_formats(
        "fn f() : void {\n    log(\n        \"short\"\n    );\n}\n",
        "fn f() : void {\n    log(\"short\");\n}\n",
    );
}

#[test]
fn test_new_array_allocation_keeps_its_element_type_and_count() {
    assert_formats(
        "fn f(n : i32) : void { let a = new   i32[ n*2 ]; }\n",
        "fn f(n : i32) : void {\n    let a = new i32[n * 2];\n}\n",
    );
}

#[test]
fn test_unzeroed_array_allocation_keeps_its_modifier() {
    assert_formats(
        "fn f(n : i32) : void { unsafe { let a = new   unzeroed  i32[ n ]; } }
",
        "fn f(n : i32) : void {
    unsafe {
        let a = new unzeroed i32[n];
    }
}
",
    );
}

#[test]
fn test_ownership_verbs_keep_one_space_before_their_operand() {
    assert_formats(
        "fn f(c : Cell) : void { let s = share   c; let u = unshare  s; let w = downgrade   s; let b = upgrade  w; }\n",
        "fn f(c : Cell) : void {\n    let s = share c;\n    let u = unshare s;\n    let w = downgrade s;\n    let b = upgrade w;\n}\n",
    );
}

#[test]
fn test_share_new_object_and_buffer_format_without_a_call_shape() {
    assert_formats(
        "fn f(n : i32) : void { let a = share new Cell( 1 ); let b = share new i32[ n ]; }\n",
        "fn f(n : i32) : void {\n    let a = share new Cell(1);\n    let b = share new i32[n];\n}\n",
    );
}

#[test]
fn test_ownership_verbs_nest_and_take_postfix_in_their_operand() {
    assert_formats(
        "fn f(n : Node) : void { let a = upgrade downgrade n.parent; let b = unshare share n; }\n",
        "fn f(n : Node) : void {\n    let a = upgrade downgrade n.parent;\n    let b = unshare share n;\n}\n",
    );
}

/// A name spelled like a verb keeps its call: the formatter must not turn
/// `upgrade(x)` into `upgrade (x)` or fold it into a verb.
#[test]
fn test_a_call_named_like_a_verb_is_left_a_call() {
    assert_formats(
        "fn f(x : i32) : i32 { return upgrade(x) + share; }\n",
        "fn f(x : i32) : i32 {\n    return upgrade(x) + share;\n}\n",
    );
}

/// A list written stacked inside `${…}` is laid out by width like every other
/// list there, so the output is a fixed point.
#[test]
fn test_a_stacked_array_inside_an_interpolation_is_idempotent() {
    let once = fmt("fn f() : string { return `${[\na,\nb][0]}`; }\n");
    assert_eq!(fmt(&once), once);
}
