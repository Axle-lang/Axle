//! What `param_keeps` states, on programs that reach the argument in roundabout ways.

use axle_hir_core::verdict::BodyKeep;

use axle_hir::program::{HirFunction, HirProgram};

use crate::tests::analyze_code;

const TYPES: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
class Box {
    pub card : Card; pub shared : Shared<Card> | null;
    Box(own card : Card) { self.card = card; self.shared = null; }
    pub fn put(mut self, own card : Card) : void { self.card = card; }
    pub fn look(self, card : Card) : i32 { return card.v + self.card.v; }
}
";

/// The program made of [`TYPES`] and `bodies`.
fn program(bodies: &str) -> HirProgram {
    let source = format!("{TYPES}{bodies}\nfn main() : i32 {{ return 0; }}");
    analyze_code(&source).unwrap_or_else(|errors| panic!("{bodies}\n{errors:?}"))
}

/// What `f` states of each of its parameters.
fn stated_by_f(bodies: &str) -> Vec<Option<BodyKeep>> {
    let program = program(bodies);
    let mut functions = program.functions.iter();
    let f = functions.find(|function| function.name == "f");
    let stated = |f: &HirFunction| f.params.iter().map(|param| param.body_keep).collect();
    f.map(stated).expect("the fixture declares `f`")
}

#[test]
fn test_param_keeps_states_what_the_body_does_with_each_argument() {
    let cases = [
        ("fn f(c : Card) : i32 { return c.v; }", BodyKeep::Nothing),
        (
            "fn f(own c : Card, mut b : Box) : void { b.card = c; }",
            BodyKeep::Sole,
        ),
        (
            "fn f(own c : Card, mut b : Box) : void { let d = c; let e = d; b.card = e; }",
            BodyKeep::Sole,
        ),
        (
            "fn f(c : Shared<Card>, mut b : Box) : void { b.shared = c; }",
            BodyKeep::Retained,
        ),
    ];
    for (body, expected) in cases {
        assert_eq!(stated_by_f(body)[0], Some(expected), "{body}");
    }
}

/// The answer crosses the calls: through a method, a constructor, two functions that
/// call each other, and a trait whose implementers disagree.
#[test]
fn test_param_keeps_states_what_the_callees_do() {
    let kept = [
        "fn f(own c : Card, mut b : Box) : void { b.put(own c); }",
        "fn f(own c : Card) : Box { return new Box(own c); }",
        "fn g(own c : Card, mut b : Box, n : i32) : void { if (n == 0) { b.card = c; } else { f(own c, mut b, n - 1); } }
fn f(own c : Card, mut b : Box, n : i32) : void { g(own c, mut b, n); }",
        "trait Sink { fn take(mut self, own c : Card) : void; }
class Keeps : Sink { pub b : Box; Keeps(own b : Box) { self.b = b; } pub fn take(mut self, own c : Card) : void { self.b.card = c; } }
class Reads : Sink { pub n : i32; Reads() { self.n = 0; } pub fn take(mut self, own c : Card) : void { self.n = c.v; } }
fn f(own c : Card, mut s : Sink) : void { s.take(own c); }",
    ];
    for body in kept {
        assert_eq!(stated_by_f(body)[0], Some(BodyKeep::Sole), "{body}");
    }
    let read = "fn f(c : Card, b : Box) : i32 { return b.look(c); }";
    assert_eq!(stated_by_f(read), [Some(BodyKeep::Nothing); 2]);
}

/// The destructors a pass writes and the functions nobody calls are stated with the rest:
/// a body left out would be read again by every pass that asks.
#[test]
fn test_param_keeps_leaves_no_parameter_of_a_plain_program_unstated() {
    let program = program("fn f(own c : Card, mut b : Box) : void { b.put(own c); }");
    let unstated: Vec<&str> = program
        .functions
        .iter()
        .filter(|function| !function.states_what_it_keeps())
        .map(|function| function.name.as_str())
        .collect();
    assert!(unstated.is_empty(), "{unstated:?}");
}

/// A body that hands a text to an exception or to a collection hands over a copy, so the
/// text stays the caller's to release. A constructor that stores its text, or passes it to
/// its base, keeps the text itself: there the copy is made by whoever builds the object.
#[test]
fn test_param_keeps_reads_a_text_again_once_it_is_copied() {
    let source = "use std::collections::ArrayList;
exception Refused { Refused(m : string) { super(m); } }
class Label { pub text : string; Label(own m : string) { self.text = m; } }
fn throws(m : string) : void ! Exception { throw Exception(m); }
fn refuses(m : string) : void ! Refused { throw Refused(m); }
fn lists(m : string, mut names : ArrayList<string>) : void { names.add(m); }
fn main() : i32 { return 0; }";
    let program = analyze_code(source).unwrap_or_else(|errors| panic!("{errors:?}"));
    let stated_by = |name: &str| {
        let mut functions = program.functions.iter();
        let stating = functions.find(|function| function.name == name);
        let text = stating.and_then(|stating| stating.params.iter().find(|p| p.ty.is_string()));
        let keep = text.and_then(|text| text.body_keep);
        keep.unwrap_or_else(|| panic!("`{name}` states nothing of its text"))
    };
    for copying in ["throws", "refuses", "lists"] {
        assert_eq!(stated_by(copying), BodyKeep::Nothing, "{copying}");
    }
    for keeping in ["Refused::__ctor", "Label::__ctor"] {
        assert_ne!(stated_by(keeping), BodyKeep::Nothing, "{keeping}");
    }
}
