//! Declaration / aggregate-type formatter tests
//! (`crates/6-tools/axle_fmt/src/lower/{decls,aggregates,types}.rs`).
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
    let expected = "exception E {}\nfn f<T : Comparable>(x : T) : T ! E {\n    return x;\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out, "generic + throws signature is idempotent");
}

#[test]
fn test_variable_decl_writable_marker_precedes_the_name() {
    assert_formats(
        "fn f() : void { let mut x:i32=1; }\n",
        "fn f() : void {\n    let mut x : i32 = 1;\n}\n",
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
    assert_formats("use std::{io,net as n};\n", "use std::{io, net as n};\n");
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
    // Traits are not yet reconstructed from the AST (their impl-block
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
fn test_future_and_range_generic_types_render_with_surface_spelling() {
    let out = fmt("fn f():Future<i32>{return spawn g();}\nfn h():Range<i32>{return 0..10;}\n");
    let expected = "fn f() : Future<i32> {\n    return spawn g();\n}\nfn h() : Range<i32> {\n    return 0..10;\n}\n";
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
    let src = "fn f() : void { let mut a = [alpha1111, beta2222, gamma3333, delta4444, epsilon555, zeta6666]; }\n";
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

#[test]
fn test_documented_field_after_field_run_gets_a_blank_line() {
    // A doc comment opens a new documented member, so it must not be glued
    // to the `;` of the field above it.
    let src = "class W {\n    display : ptr;\n    window : i64;\n    /**\n     * The cursor that draws nothing.\n     */\n    blank : i64;\n}\n";
    let out = fmt(src);
    assert!(
        out.contains("window  : i64;\n\n    /**"),
        "a blank line separates the field run from the documented field:\n{out}"
    );
    assert_eq!(fmt(&out), out, "the inserted blank is idempotent");
}

#[test]
fn test_documented_field_line_doc_form_gets_a_blank_line() {
    // The `///` line form documents an item exactly as `/** … */` does. The
    // member is a field on both sides of the boundary, so the field/method
    // rule cannot account for the blank.
    let src = "class C {
    a : i32;
    /// The width.
    w : i32;
}
";
    let out = fmt(src);
    assert!(
        out.contains(
            "a : i32;

    /// The width."
        ),
        "a `///` run also opens a separated member:
{out}"
    );
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_documented_toplevel_decl_after_another_gets_a_blank_line() {
    let out = fmt("fn a() : void {}\n/** Does b. */\nfn b() : void {}\n");
    assert_eq!(
        out,
        "fn a() : void {}\n\n/** Does b. */\nfn b() : void {}\n"
    );
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_undocumented_member_run_stays_tight() {
    // The rule keys on documentation, not on comments: a plain `//` or
    // `/* … */` remark leaves the run glued, which is what keeps a block of
    // fields reading as one block.
    let src = "class C {\n    a : i32;\n    b : i32;\n    /* plain */\n    c : i32;\n    // note\n    d : i32;\n}\n";
    let out = fmt(src);
    assert!(!out.contains("\n\n"), "no blank line is invented:\n{out}");
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_documented_first_member_keeps_no_leading_blank() {
    // Nothing precedes the first member of a body, nor the first
    // declaration of a file — there is no boundary to mark.
    let out = fmt("/** Head. */\nclass C {\n    /** Doc. */\n    a : i32;\n    b : i32;\n}\n");
    assert_eq!(
        out,
        "/** Head. */\nclass C {\n    /** Doc. */\n    a : i32;\n    b : i32;\n}\n"
    );
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_documented_member_honours_max_blank_lines_zero() {
    // A project that bans blank lines keeps the last word: the forced
    // separation is capped by `max_blank_lines` like every other blank.
    let cfg = FmtConfig::from_overrides(&FmtOverrides {
        max_blank_lines: Some(0),
        ..Default::default()
    });
    let src = "class C {\n    a : i32;\n    /** Doc. */\n    b : i32;\n}\n";
    let out = format_source(src, &cfg).expect("format");
    assert!(!out.contains("\n\n"), "no blank line is forced in:\n{out}");
}

#[test]
fn test_documented_statement_in_a_block_keeps_author_spacing() {
    // Inside a body a doc block is a remark on the next statement, not a
    // new documented item, so the formatter leaves the spacing alone.
    let src =
        "fn f() : void {\n    let mut a : i32 = 1;\n    /** note */\n    let mut b : i32 = 2;\n}\n";
    assert_formats(src, src);
}

#[test]
fn test_documented_method_after_a_method_gets_a_blank_line() {
    // Both members are methods, so the field/method boundary rule does not
    // apply — the documentation alone earns the separation.
    let src = "class C {\n    fn m(self) : i32 { return 1; }\n    /** Doubles it. */\n    fn n(self) : i32 { return 2; }\n}\n";
    let out = fmt(src);
    assert!(
        out.contains("    }\n\n    /** Doubles it. */"),
        "a documented method is separated from the method above:\n{out}"
    );
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_documented_method_after_a_comma_field_stays_above_it() {
    // A class field may end with `,` as well as `;`. The member walk that
    // finds a method's first byte starts from the nearest `; … { … }`, and a
    // comma is none of the three — so the walk began at the field above and
    // the doc comment fell to the body's own sequence, which re-emitted it
    // inside the method it documents.
    let src =
        "class C {\n    f : i32,\n    /** Doubles it. */\n    fn a(self) : i32 { return 1; }\n}\n";
    let expected = "class C {\n    f : i32;\n\n    /** Doubles it. */\n    fn a(self) : i32 {\n        return 1;\n    }\n}\n";
    assert_formats(src, expected);
}

#[test]
fn test_documented_method_after_a_banner_comment_stays_above_it() {
    // A comment is not code: the `;` written inside a banner is not a member
    // boundary, and a walk that reads it as one starts inside the banner and
    // hands the member below it a first byte that precedes its own doc.
    let src = "class C {\n    /** One. */\n    fn one(self) : i32 { return 1; }\n\n    // ─── Sinks (one per stream; the fn below writes it) ─────\n\n    /** Two. */\n    fn two(self) : i32 { return 2; }\n}\n";
    let expected = "class C {\n    /** One. */\n    fn one(self) : i32 {\n        return 1;\n    }\n\n    // ─── Sinks (one per stream; the fn below writes it) ─────\n\n    /** Two. */\n    fn two(self) : i32 {\n        return 2;\n    }\n}\n";
    assert_formats(src, expected);
}

/// The formatter's one absolute rule: what it hands back must be the same
/// program. An `extern "C"` on a struct says the layout belongs to the
/// other side of an ABI boundary, and dropping it returns a source that
/// compiles and describes different memory — a failure nothing downstream
/// can catch, because both versions are valid.
#[test]
fn test_extern_struct_keeps_its_abi_marker() {
    let src = "pub extern \"C\" struct timespec {\n\
               \x20   pub tv_sec : i64;\n\
               }\n";
    let out = fmt(src);
    assert!(
        out.contains("pub extern \"C\" struct timespec"),
        "the marker must survive a reformat: {out}"
    );
}

/// The library an `extern … from` block names is the link line's only
/// source, and the long form has no way to say it. The block is sugar the
/// parser desugars, so the formatter has to be able to put it back.
#[test]
fn test_extern_block_is_printed_back_with_its_library() {
    let src = "extern \"C\" from \"X11\" {\n\
               \x20   fn XFlush(display : ptr) : i32;\n\
               \x20   fn XSync(display : ptr, discard : i32) : i32;\n\
               }\n";
    let out = fmt(src);
    assert!(
        out.contains("extern \"C\" from \"X11\" {"),
        "the block and its library must survive: {out}"
    );
    assert!(
        !out.contains("extern \"C\" fn XFlush"),
        "a member must not be flattened to the long form, which cannot \
         name the library: {out}"
    );
    assert_eq!(
        out.matches("extern \"C\"").count(),
        1,
        "the marker belongs to the block, not to each member: {out}"
    );
}

/// A comment between the `{` and the first member belongs inside the
/// block. The members' spans start after it, so a block whose span opened
/// at its first member would let the enclosing sequence drain the comment
/// out — printing it above the block, attached to nothing.
#[test]
fn test_extern_block_keeps_a_members_doc_inside() {
    let src = "extern \"C\" from \"c\" {\n\
               \x20   /** The monotonic clock. */\n\
               \x20   fn clock_gettime(clock : i32, out : ptr) : i32;\n\
               }\n";
    let out = fmt(src);
    let block_at = out.find("extern \"C\" from").expect("the block is printed");
    let doc_at = out
        .find("/** The monotonic clock. */")
        .expect("the doc survives");
    assert!(doc_at > block_at, "the doc stays inside the block: {out}");
}

/// Two blocks over one library, written apart, stay two: the grouping
/// follows the author's, and a run ends where they ended it.
#[test]
fn test_two_blocks_over_one_library_are_not_merged() {
    let src = "extern \"C\" from \"c\" {\n\
               \x20   fn getpid() : i32;\n\
               }\n\
               \n\
               fn between() : i32 {\n\
               \x20   return 0;\n\
               }\n\
               \n\
               extern \"C\" from \"c\" {\n\
               \x20   fn getppid() : i32;\n\
               }\n";
    let out = fmt(src);
    assert_eq!(
        out.matches("extern \"C\" from \"c\" {").count(),
        2,
        "a declaration between two blocks ends the run: {out}"
    );
}

/// The parser copies a block's annotations onto every member, so a printer
/// that read only the members would move `@target` off the block and onto each
/// function — selecting the same declarations, but no longer as a block.
#[test]
fn test_extern_block_annotation_stays_on_the_block_head() {
    let src = "@target(os = windows)\n\
               extern \"C\" from \"k\" {\n\
               \x20   fn a() : i32;\n\
               \x20   fn b() : i32;\n\
               }\n";
    let out = fmt(src);
    let annotation_at = out.find("@target").expect("the annotation survives");
    let head_at = out
        .find("extern \"C\" from \"k\" {")
        .expect("the block survives");
    let first_member_at = out.find("fn a()").expect("the member survives");
    assert!(
        annotation_at < head_at && head_at < first_member_at,
        "the annotation leads the block head: {out}"
    );
    assert_eq!(
        out.matches("@target").count(),
        1,
        "the annotation is not repeated on each member: {out}"
    );
    assert_eq!(fmt(&out), out, "the block form is a fixed point");
}

/// A member's own annotation is the member's: it stays inside the block, and
/// the block gains none it did not write.
#[test]
fn test_extern_block_member_annotation_stays_on_the_member() {
    let src = "extern \"C\" from \"k\" {\n\
               \x20   @target(os = windows)\n\
               \x20   fn a() : i32;\n\
               \x20   fn b() : i32;\n\
               }\n";
    let out = fmt(src);
    let head_at = out
        .find("extern \"C\" from \"k\" {")
        .expect("the block survives");
    let annotation_at = out.find("@target").expect("the annotation survives");
    assert!(head_at < annotation_at, "the annotation is inside: {out}");
    assert_eq!(out.matches("@target").count(), 1, "{out}");
    assert_eq!(fmt(&out), out, "the block form is a fixed point");
}

/// Two adjacent blocks over one library that select differently are two
/// blocks: merging them would apply one block's `@target` to the other's
/// members.
#[test]
fn test_adjacent_blocks_with_different_targets_are_not_merged() {
    let src = "@target(os = windows)\n\
               extern \"C\" from \"k\" {\n\
               \x20   fn a() : i32;\n\
               }\n\
               @target(os = linux)\n\
               extern \"C\" from \"k\" {\n\
               \x20   fn b() : i32;\n\
               }\n";
    let out = fmt(src);
    assert_eq!(
        out.matches("extern \"C\" from \"k\" {").count(),
        2,
        "different selections keep the blocks apart: {out}"
    );
    assert_eq!(out.matches("@target").count(), 2, "{out}");
    assert_eq!(fmt(&out), out, "the block form is a fixed point");
}

/// Formatting is idempotent: the second pass changes nothing. Without
/// this a round-trip bug can hide as "it settles after a few runs".
#[test]
fn test_formatting_an_extern_block_twice_changes_nothing() {
    let src = "pub extern \"C\" struct XColor {\n\
               \x20   pub pixel : u64;\n\
               }\n\
               \n\
               extern \"C\" from \"X11\" {\n\
               \x20   fn XFlush(display : ptr) : i32;\n\
               }\n";
    let once = fmt(src);
    assert_eq!(
        fmt(&once),
        once,
        "the formatter has reached its fixed point"
    );
}

/// A field's default is what makes it optional in a brace literal.
/// Dropping it turns every `T { … }` that omitted the field into an
/// E0743 — a source the formatter accepted and the compiler refuses.
#[test]
fn test_struct_field_keeps_its_default() {
    let src = "pub struct Event {\n\
               \x20   pub kind : i32;\n\
               \x20   pub repeat : bool = false;\n\
               \x20   pub scale : f64 = 1.5;\n\
               }\n";
    let out = fmt(src);
    assert!(out.contains("= false;"), "the bool default survives: {out}");
    assert!(out.contains("= 1.5;"), "and the float one: {out}");
}

/// A `match` in statement position ends with its own `}`. Appending the
/// expression statement's `;` hands back a source the parser refuses —
/// the formatter's output has to be a program, not just text.
#[test]
fn test_statement_match_takes_no_semicolon() {
    let src = "fn main() : i32 {\n\
               \x20   let x : i32 = 1;\n\
               \x20   match x {\n\
               \x20       1 => {\n\
               \x20           x = 2;\n\
               \x20       },\n\
               \x20       _ => {},\n\
               \x20   }\n\
               \x20   return x;\n\
               }\n";
    let out = fmt(src);
    assert!(
        !out.contains("};\n    return"),
        "no terminator after the match's brace: {out}"
    );
}

/// Every rung of the visibility ladder survives a round trip.
///
/// The formatter rebuilds a declaration from the AST, so a rung it does
/// not know how to print is a rung it silently deletes — and it reports
/// success while doing it. That is the one failure mode a formatter has
/// that cannot be noticed by reading its output: the marker is simply not
/// there any more.
#[test]
fn test_every_visibility_rung_survives_formatting() {
    for marker in ["", "pub(derived) ", "pub(file) ", "pub(crate) ", "pub "] {
        // A field, where the `:`-alignment pass also has to make room.
        let src = format!("class C {{\n    {marker}a : i64;\n}}\n");
        let out = fmt(&src);
        assert!(
            out.contains(&format!("{marker}a")),
            "field marker `{marker}` was dropped:\n{out}"
        );
        assert_eq!(fmt(&out), out, "formatting must be idempotent");
    }
    for marker in ["", "pub(crate) ", "pub(file) ", "pub "] {
        // A top-level item, which takes a different path.
        let src = format!("{marker}fn f() : i64 {{\n    return 1;\n}}\n");
        let out = fmt(&src);
        assert!(
            out.starts_with(marker.trim_end()),
            "item marker `{marker}` was dropped:\n{out}"
        );
        assert_eq!(fmt(&out), out, "formatting must be idempotent");
    }
}

/// A brace literal's `..base` survives a round trip.
///
/// Same failure as a dropped visibility rung and the same reason: the
/// formatter rebuilds the expression from the AST, and `StructInit`'s
/// pattern matched `..`, so the spread was never read and never printed.
/// What it deletes is the initialiser for every field the literal does
/// not name, which the compiler then refuses — or, where the fields all
/// have defaults, silently changes the value.
#[test]
fn test_struct_literal_spread_survives_formatting() {
    for src in [
        "fn f() : i64 {\n    let mut s = S { ..base() };\n    return 0;\n}\n",
        "fn f() : i64 {\n    let mut s = S { a: 1, ..base() };\n    return 0;\n}\n",
    ] {
        let out = fmt(src);
        assert!(out.contains("..base()"), "spread was dropped:\n{out}");
        assert!(
            !out.contains(",\n}") && !out.contains(", }"),
            "no comma may follow the spread, which closes the literal:\n{out}"
        );
        assert_eq!(fmt(&out), out, "formatting must be idempotent");
    }
}

/// A blank line the author wrote between two members survives.
///
/// A method, a constructor and a destructor anchor on their body's `{`,
/// which is where their trivia is drained from — and there is never a
/// blank line between a signature and its own brace, so measuring the
/// separation there reads every member as glued to the one above it.
#[test]
fn test_blank_line_between_members_survives_formatting() {
    let src = "class N {\n\
               \x20   pub(file) id : i64;\n\
               \n\
               \x20   constructor(v : i64) {\n\
               \x20       self.id = v;\n\
               \x20   }\n\
               \n\
               \x20   drop() {\n\
               \x20       println(self.id);\n\
               \x20   }\n\
               }\n";
    let out = fmt(src);
    assert_eq!(out, src, "the author's separation was rewritten");
    assert_eq!(fmt(&out), out, "formatting must be idempotent");
}

/// An argument list the author stacked stays stacked, even when it fits.
///
/// Width is not the only thing a list is judged on: three parallel
/// expressions read as a table stacked and as a wall inlined, and only
/// the author knows which was meant.
#[test]
fn test_author_broken_argument_list_stays_broken() {
    let src = "fn mix(a : i32, b : i32, c : i32) : i32 {\n\
               \x20   return rgb(\n\
               \x20       a + b,\n\
               \x20       b + c,\n\
               \x20       c + a\n\
               \x20   );\n\
               }\n";
    let out = fmt(src);
    assert_eq!(out, src, "the author's stacking was collapsed");
    assert_eq!(fmt(&out), out, "formatting must be idempotent");
    // The converse: a list written flat and fitting is left flat.
    let flat = "fn f() : i32 {\n    return g(1, 2, 3);\n}\n";
    assert_eq!(fmt(flat), flat, "a flat list must not be stacked");
}

/// A `pub` method keeps its visibility.
///
/// A class member is lowered straight to its own kind and never travels
/// through the declaration path that prepends the marker, so the marker has to
/// be put back on the member path. Dropped, the formatter rewrites a library's
/// public surface into a private one and reports success — which is what it did
/// to every `pub fn` in the standard library's containers.
#[test]
fn test_class_method_keeps_its_pub_marker() {
    let src = "class C {\n    pub fn size(self) : i32 {\n        return 0;\n    }\n}\n";
    assert_formats(src, src);
}

/// And so does a `pub` method on a `struct`, which reaches the same renderer by
/// a second path — a fix applied to one is not applied to the other.
#[test]
fn test_struct_method_keeps_its_pub_marker() {
    let src = "struct S {\n    x : i32;\n\n    pub fn get(self) : i32 {\n        return self.x;\n    }\n}\n";
    assert_formats(src, src);
}

/// A statement-position `match type` takes no `;`.
///
/// It ends with its own `}` and the parser refuses a terminator after it, so
/// appending one hands back a source that does not parse. The guard that
/// already knew this named only the value `match`; `match type` is its own
/// expression variant and fell through to the branch that adds the terminator.
#[test]
fn test_statement_match_type_takes_no_terminator() {
    let src = "fn f<T>() : void {\n    match type T {\n        i32 => g(),\n        _ => h(),\n    }\n}\n";
    let out = fmt(src);
    assert!(
        !out.contains("};"),
        "a statement-position `match type` must not gain a `;`: {out}"
    );
    assert_eq!(fmt(&out), out, "the terminator-free form is idempotent");
}

/// An `exception` whose implicit base carries a trait keeps that base written.
///
/// The parser reads the *first* `:` entry as the base and every later one as a
/// trait, so a head printed as `: Loggable` re-parses with `Loggable` promoted
/// into the base slot — a different declaration, and one that stays stable
/// under a second format, so idempotency alone never sees it.
#[test]
fn test_exception_base_is_printed_when_a_trait_follows_it() {
    let src = "exception Boom : Exception, Loggable {}\n";
    assert_formats(src, src);
}

/// The other half: with no trait behind it the base stays unwritten, so the
/// clause above does not put `Exception` back into every head.
#[test]
fn test_exception_implicit_base_stays_unwritten_alone() {
    assert_formats("exception Boom : Exception {}\n", "exception Boom {}\n");
}

/// A blank line above a member opens it, and a modifier or an annotation is
/// part of the member: the blank is measured from the member's first token, not
/// from the `fn` keyword, which would read every `static` / `pub` / `@ann` member
/// as glued to the one above it.
#[test]
fn test_blank_line_above_a_modified_or_annotated_member_survives() {
    let src = "class C {\n    fn a() : void {\n    }\n\n    static fn b() : void {\n    }\n\n    pub fn c() : void {\n    }\n\n    @inline\n    fn d() : void {\n    }\n}\n";
    let expected = "class C {\n    fn a() : void {}\n\n    static fn b() : void {}\n\n    pub fn c() : void {}\n\n    @inline\n    fn d() : void {}\n}\n";
    assert_formats(src, expected);
}

/// A documented enum variant is its own item, but the doc comment above it
/// does not separate it from the variant before: the author wrote the
/// variants as one list, and the formatter keeps that list.
#[test]
fn test_documented_enum_variants_are_not_forced_apart() {
    let src = "enum E {\n    /** One. */\n    A,\n    /** Two. */\n    B,\n}\n";
    assert_formats(src, src);
}

/// The alignment run stops at the blank line the author put *above* a field's
/// doc comment: the run is measured from where the field's doc comment starts, so
/// unrelated fields are not padded to one column.
#[test]
fn test_field_alignment_stops_at_a_blank_above_the_doc() {
    let src = "struct S {\n    a : i32 = 0;\n\n    /** Doc. */\n    veryLongName : i32 = 0;\n}\n";
    assert_formats(src, src);
}

/// The parentheses of `(T | null)[]` are what make the elements nullable:
/// without them the type reads as a nullable array, a different type. After
/// `new` they are needed for the same reason.
#[test]
fn test_array_of_nullable_elements_keeps_its_parentheses() {
    let src = "fn f(slots : (i32 | null)[]) : void {\n    let mut s : (i32 | null)[] = new (i32 | null)[4];\n}\n";
    assert_formats(src, src);
}

/// A one-element tuple keeps its comma: `(i32)` is just `i32`.
#[test]
fn test_one_element_tuple_type_keeps_its_comma() {
    let src = "fn f(pair : (i32,)) : void {}\n";
    assert_formats(src, src);
}
