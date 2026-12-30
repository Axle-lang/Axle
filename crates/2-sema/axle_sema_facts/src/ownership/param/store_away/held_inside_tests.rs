//! A parameter put inside another value, in both directions: kept when that value
//! outlives the call, left alone when it dies with the frame.

use crate::test_support::analyze_code;

use super::tests::{stored_keeps, stored_params};
use super::Keep;

const KEEPERS: &str = r#"struct Line { pub src : string = ""; pub size : i32 = 0; }
struct Nums { pub all : i64[]; pub size : i32 = 0; }
struct Outer { pub inner : Line; pub depth : i32 = 0; }
enum Word { None, Text(string), Both(string, i32) }
class Sink {
    pub line : Line;
    pub outer : Outer;
    pub word : Word;
    pub pair : (string, i32);
    pub text : string;
    pub size : i32;
    Sink() {
        self.line = Line {};
        self.outer = Outer { inner: Line {} };
        self.word = Word::None;
        self.pair = ("", 0);
        self.text = "";
        self.size = 0;
    }
    pub fn put(mut self, s : string) : void { self.line = Line { src: s }; }
}
class Store { pub nums : Nums; Store(n : i64[]) { self.nums = Nums { all: n }; } }
fn fill(mut l : Line, s : string) : void { l.src = s; }
fn refill(mut l : Line, s : string) : void { l = Line { src: s }; }
fn main() : i32 { return 0; }
"#;

/// Whether `body`, given a sink to fill and a text, keeps the text.
fn keeps_the_text(body: &str) -> bool {
    let source = format!("{KEEPERS}fn job(mut k : Sink, s : string, c : bool) : void {{ {body} }}");
    let program = analyze_code(&source).unwrap_or_else(|errors| panic!("{body}: {errors:?}"));
    stored_params(&program, "job")[1]
}

#[test]
fn test_store_away_a_text_inside_a_stored_value_is_kept() {
    for body in [
        "k.line = Line { src: s };",
        "k.line = Line { size: 3, src: s };",
        "k.outer = Outer { inner: Line { src: s } };",
        "k.outer.inner = Line { src: s };",
        "k.word = Word::Text(s);",
        "k.word = Word::Both(s, 1);",
        "k.pair = (s, 1);",
        "k.line = c ? Line { src: s } : Line {};",
        "k.line = Line { src: c ? s : \"\" };",
        "k.word = match (c) { true => Word::Text(s), _ => Word::None, };",
        "if (c) { k.line = Line { src: s }; }",
        "for (i of 0..3) { k.line = Line { src: s, size: i }; }",
    ] {
        assert!(keeps_the_text(body), "{body}");
    }
}

/// The value is named first, and it is the name that reaches the field.
#[test]
fn test_store_away_a_text_inside_a_named_value_is_kept() {
    for body in [
        "let l = Line { src: s }; k.line = l;",
        "let l = Line { src: s }; let m = l; k.line = m;",
        "var l = Line {}; l = Line { src: s }; k.line = l;",
        "var l = Line {}; l.src = s; k.line = l;",
        "let l = Line { src: s }; k.outer = Outer { inner: l };",
        "let t = s; k.line = Line { src: t };",
        "let p = (s, 1); k.pair = p;",
        "let w = Word::Text(s); k.word = w;",
    ] {
        assert!(keeps_the_text(body), "{body}");
    }
}

/// Taken back out of the value that carried it, the text is still the caller's.
#[test]
fn test_store_away_a_text_read_back_out_of_a_value_is_kept() {
    for body in [
        "let l = Line { src: s }; k.text = l.src;",
        "let o = Outer { inner: Line { src: s } }; k.text = o.inner.src;",
        "let p = (s, 1); k.text = p.0;",
        "let l = Line { src: s }; k.line = Line { src: l.src };",
        "let w = Word::Text(s); match (w) { Word::Text(x) => { k.text = x; }, _ => { }, }",
    ] {
        assert!(keeps_the_text(body), "{body}");
    }
}

/// The function that keeps it is another one.
#[test]
fn test_store_away_a_text_relayed_to_a_keeper_is_kept() {
    for body in [
        "k.put(s);",
        "let t = s; k.put(t);",
        "k.put(c ? s : \"\");",
        "let l = Line { src: s }; k.put(l.src);",
        "fill(mut k.line, s);",
        "refill(mut k.line, s);",
        "fill(mut k.outer.inner, c ? s : \"\");",
    ] {
        assert!(keeps_the_text(body), "{body}");
    }
}

/// The value holding the text dies with the call, or only a number leaves it.
#[test]
fn test_store_away_a_text_inside_a_value_of_the_frame_is_not_kept() {
    for body in [
        "let l = Line { src: s }; k.size = l.size;",
        "let l = Line { src: s, size: 4 }; k.line = Line { size: l.size };",
        "let p = (s, 7); k.size = p.1;",
        "let w = Word::Text(s); k.size = match (w) { Word::Text(_) => 1, _ => 0, };",
        "k.line = Line { size: s.length as i32 };",
        "k.size = c ? 1 : 2; let l = Line { src: s };",
        "let n = s.length as i32; let all = [1, n]; k.size = all[1];",
    ] {
        assert!(!keeps_the_text(body), "{body}");
    }
}

/// An array has one owner: the value that carries it into a field becomes that owner.
#[test]
fn test_store_away_an_array_inside_a_stored_value_has_one_keeper() {
    let program = analyze_code(KEEPERS).expect("the guard program must compile");
    assert_eq!(stored_keeps(&program, "Store::__ctor")[1], Keep::Sole);
}

/// A number goes wherever it is copied and leaves nothing behind.
#[test]
fn test_store_away_a_number_put_in_a_kept_array_is_not_kept() {
    let source = "enum Data { None, Ints(i32[]) }
class Holder {
    pub data : Data;
    pub all : i32[];
    Holder(n : i32) {
        let xs : i32[] = [1, 2, n, 4];
        self.data = Data::Ints(xs);
        self.all = [n];
    }
}
fn main() : i32 { return 0; }";
    let program = analyze_code(source).expect("the guard program must compile");
    assert_eq!(stored_keeps(&program, "Holder::__ctor")[1], Keep::Nothing);
}

/// A `mut` struct is the caller's: what is written into it leaves with it. One taken
/// by value dies with the call.
#[test]
fn test_store_away_a_text_written_into_a_lent_struct_is_kept() {
    let source = "struct Line { pub src : string = \"\"; pub size : i32 = 0; }
struct Outer { pub inner : Line; }
fn part(mut l : Line, s : string) : void { l.src = s; }
fn whole(mut l : Line, s : string) : void { l = Line { src: s }; }
fn deep(mut o : Outer, s : string) : void { o.inner.src = s; }
fn relay(mut o : Outer, s : string) : void { part(mut o.inner, s); }
fn size(mut l : Line, s : string) : void { l.size = s.length as i32; }
fn main() : i32 { return 0; }";
    let program = analyze_code(source).expect("the guard program must compile");
    for keeper in ["part", "whole", "deep", "relay"] {
        assert_eq!(
            stored_keeps(&program, keeper)[1],
            Keep::Retained,
            "{keeper}"
        );
    }
    assert_eq!(stored_keeps(&program, "size")[1], Keep::Nothing);
}

/// The rungs of the constructor of `Low`, two levels under the one that keeps.
fn derived_keeps(base_body: &str) -> Vec<Keep> {
    let source = format!(
        "struct Line {{ pub src : string = \"\"; }}
class Base {{ pub line : Line; pub size : i32; Base(s : string, n : i32) {{ self.line = Line {{}}; self.size = n; {base_body} }} }}
class Mid extends Base {{ Mid(n : i32, s : string) {{ super(s, n); }} }}
class Low extends Mid {{ Low(s : string, n : i32) {{ super(n, s); }} }}
fn main() : i32 {{ return 0; }}"
    );
    let program = analyze_code(&source).expect("the guard program must compile");
    stored_keeps(&program, "Low::__ctor")
}

/// `super(…)` hands its arguments to the base constructor at every level, whatever
/// order each level takes them in.
#[test]
fn test_store_away_what_a_base_constructor_keeps_reaches_the_derived_ones() {
    for base in ["self.line = Line { src: s };", "self.line.src = s;"] {
        let kept = derived_keeps(base);
        assert_eq!(kept[1], Keep::Retained, "{base}");
        assert_eq!(kept[2], Keep::Nothing, "{base}");
    }
}

#[test]
fn test_store_away_what_a_base_constructor_reads_stays_with_the_caller() {
    for base in ["", "self.size = s.length as i32;"] {
        assert_eq!(derived_keeps(base)[1], Keep::Nothing, "{base}");
    }
}
