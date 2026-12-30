//! Which strings are released when a trait call makes them, a constructor is given them,
//! or a choice picks them, read off real front-end output.
//!
//! Every positive program leaks without the rule; every negative one frees a text that
//! something else still reads.

use axle_hir::program::HirProgram;

use crate::tests;

const CALLEES: &str = "fn made(n : i32) : string { return \"value \" + n.toString(); }
fn size(s : string) : i32 { return s.length as i32; }
trait Source { fn text(self, i : i32) : string; }
class Maker : Source { Maker() {} pub fn text(self, i : i32) : string { return made(i); } }
class Joiner : Source { Joiner() {} pub fn text(self, i : i32) : string { return i > 0 ? made(i) : made(0) + \"!\"; } }
trait Label { fn name(self) : string; }
class Fresh : Label { Fresh() {} pub fn name(self) : string { return made(7); } }
class Kept : Label { pub held : string; Kept() { self.held = made(8); } pub fn name(self) : string { return self.held; } }
class Count { pub n : i32; Count(s : string) { self.n = size(s); } }
class Named { pub name : string; Named(name : string) { self.name = name; } }
class Marked { pub name : string; Marked(name : string) { self.name = name + \"!\"; } }
class Base { pub text : string; Base(text : string) { self.text = text; } }
class Derived extends Base { pub n : i32; Derived(text : string) { super(text); self.n = 1; } }
struct Line { pub src : string = \"\"; }
enum Word { None, Text(string) }
class Lined { pub line : Line; Lined(s : string) { self.line = Line { src: s }; } }
class Worded { pub word : Word; Worded(s : string) { self.word = Word::Text(s); } }
class Listed { pub all : string[]; Listed(s : string) { self.all = [s]; } }
class Paired { pub both : (string, i32); Paired(s : string) { self.both = (s, 1); } }
class Handed { pub inner : Named; Handed(s : string) { self.inner = new Named(s); } }
fn picked(f : bool) : string { return f ? made(1) : made(2); }
fn pickedOr(f : bool) : string { return match f { true => made(1), false => \"none\", }; }
fn lent(f : bool, k : Kept) : string { return f ? made(1) : k.held; }
";

/// Whether `probe`, written as `body`, frees the name `t` at its exit.
fn frees_t(result: &str, body: &str) -> bool {
    let program: HirProgram = tests::analyze_code_uninlined(&format!(
        "{CALLEES}fn probe(f : bool, s : Source, l : Label, k : Kept) : {result} {{ {body} }}
fn main() : i32 {{ return 0; }}
"
    ));
    let probe = tests::user_fn(&program, "probe");
    let named = probe.locals.iter().find(|local| local.name == "t");
    named.expect("the probe names `t`").owns_ffi_string
}

#[test]
fn test_ffi_string_made_by_every_body_of_a_trait_call_is_freed() {
    assert!(frees_t("i32", "let t = s.text(1); return size(t);"));
    assert!(frees_t(
        "i32",
        "let t = f ? s.text(1) : made(2); return size(t);"
    ));
}

/// One class of the trait returns a text it keeps.
#[test]
fn test_ffi_string_a_trait_call_may_only_lend_is_not_freed() {
    assert!(!frees_t("i32", "let t = l.name(); return size(t);"));
    assert!(!frees_t(
        "i32",
        "let t = f ? made(1) : l.name(); return size(t);"
    ));
}

#[test]
fn test_ffi_string_given_to_a_constructor_that_reads_it_is_freed() {
    for body in [
        "let t = made(1); let c = new Count(t); return c.n;",
        "let t = made(1); let m = new Marked(t); return size(m.name);",
        "let t = made(1); let c = new Count(f ? t : \"none\"); return c.n;",
        "let t = made(1); let c = share new Count(t); return c.n;",
    ] {
        assert!(frees_t("i32", body), "{body}");
    }
}

/// The object holds the text, and may be read after the name.
#[test]
fn test_ffi_string_given_to_a_constructor_that_keeps_it_is_not_freed() {
    for body in [
        "let t = made(1); let c = new Named(t); return size(c.name);",
        "let t = made(1); let c = new Derived(t); return size(c.text);",
        "let t = made(1); let c = new Named(f ? t : \"none\"); return size(c.name);",
        "let t = made(1); let c = share new Named(t); return size(c.name);",
        "let t = made(1); let c = new Lined(t); return size(c.line.src);",
        "let t = made(1); let c = new Worded(t); return 0;",
        "let t = made(1); let c = new Listed(t); return size(c.all[0]);",
        "let t = made(1); let c = new Paired(t); return size(c.both.0);",
        "let t = made(1); let c = new Handed(t); return size(c.inner.name);",
    ] {
        assert!(!frees_t("i32", body), "{body}");
    }
}

/// Releasing a literal does nothing, so one text made at run time is enough.
#[test]
fn test_ffi_string_a_choice_makes_is_freed() {
    for body in [
        "let t = f ? made(1) : \"none\"; return size(t);",
        "let t = f ? \"none\" : made(1) + \"!\"; return size(t);",
        "let t = match f { true => made(1), false => \"none\", }; return size(t);",
        "let t = f ? (size(\"a\") > 0 ? made(1) : \"x\") : made(2); return size(t);",
        "let t = picked(f); return size(t);",
        "let t = pickedOr(f); return size(t);",
    ] {
        assert!(frees_t("i32", body), "{body}");
    }
}

/// An arm names a text somebody else holds, or no arm made one.
#[test]
fn test_ffi_string_a_choice_may_only_lend_is_not_freed() {
    for body in [
        "let t = f ? made(1) : k.held; return size(t);",
        "let a = made(2); let t = f ? made(1) : a; return size(t) + size(a);",
        "let t = match f { true => made(1), false => k.held, }; return size(t);",
        "let t = lent(f, k); return size(t);",
        "let t = f ? \"yes\" : \"no\"; return size(t);",
    ] {
        assert!(!frees_t("i32", body), "{body}");
    }
}

/// The text a choice made leaves with its name.
#[test]
fn test_ffi_string_a_choice_makes_and_hands_out_is_not_freed() {
    let chosen = "let t = f ? made(1) : \"none\";";
    for (result, out) in [
        ("string", "return t;"),
        ("string", "return f ? t : \"other\";"),
        ("string[]", "return [t];"),
        ("Named", "return new Named(t);"),
        (
            "i32",
            "let h = new Kept(); h.held = t; return size(h.held);",
        ),
    ] {
        let body = format!("{chosen} {out}");
        assert!(!frees_t(result, &body), "{body}");
    }
}
