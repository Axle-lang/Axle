//! Which strings keep their release when a call hands one of its arguments
//! back, read off real front-end output.
//!
//! Every program frees too much without the rule: the caller releases a buffer
//! it is returning, or that it stored somewhere that outlives it.

use axle_hir::program::HirProgram;

use crate::tests;

const CALLEES: &str = "struct Line { pub src : string = \"\"; }
class Kept {
    pub(file) s : string;
    Kept() { self.s = \"\"; }
    pub fn keep(mut self, own s : string) : void { self.s = s; }
}
fn made(n : i32) : string { return \"value \" + n.toString(); }
fn first(a : string, b : string) : string { return a; }
fn second(a : string, b : string) : string { return b; }
fn either(a : string, b : string, f : bool) : string { if (f) { return a; } return b; }
fn padded(a : string) : string { if (a.length > 3) { return a; } return a + \" \"; }
fn copied(a : string) : string { return a + \"!\"; }
fn relayed(a : string, b : string) : string { return second(b, a); }
fn source(l : Line) : string { return l.src; }
enum Word { None, Text(string) }
fn wrapped(a : string) : Line { return Line { src: a }; }
fn wrapped_twice(a : string) : Line { return wrapped(a); }
fn wrapped_copy(a : string) : Line { return Line { src: a + \"!\" }; }
fn worded(a : string) : Word { return Word::Text(a); }
fn listed(a : string) : string[] { return [a]; }
fn added(names : string[], a : string) : string[] { return [...names, a]; }
fn paired(a : string) : (string, i32) { return (a, 1); }
";

/// The names among `names` that `probe`, written as `body`, frees at its exit.
fn freed(result: &str, body: &str, names: &[&'static str]) -> Vec<&'static str> {
    let program: HirProgram = tests::analyze_code_uninlined(&format!(
        "{CALLEES}fn probe(f : bool) : {result} {{
    let a = made(1);
    let b = made(2);
    {body}
}}
fn main() : i32 {{ probe(true); return 0; }}
"
    ));
    freed_in(&program, "probe", names)
}

/// The names among `names` that `function` frees at its exit.
fn freed_in(program: &HirProgram, function: &str, names: &[&'static str]) -> Vec<&'static str> {
    let body = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .expect("the fixture declares the function");
    names
        .iter()
        .copied()
        .filter(|name| {
            body.locals
                .iter()
                .any(|local| local.name == *name && local.owns_ffi_string)
        })
        .collect()
}

#[test]
fn test_ffi_string_an_argument_handed_back_and_returned_is_not_freed() {
    for (body, kept_here) in [
        ("return first(a, b);", vec!["b"]),
        ("return second(a, b);", vec!["a"]),
        ("return relayed(a, b);", vec!["b"]),
        ("return either(a, b, f);", vec![]),
        ("return second(a, second(a, b));", vec!["a"]),
        ("return padded(a);", vec!["b"]),
        ("return f ? first(a, b) : \"none\";", vec!["b"]),
        (
            "return match f { true => second(a, b), false => \"none\" };",
            vec!["a"],
        ),
    ] {
        assert_eq!(freed("string", body, &["a", "b"]), kept_here, "{body}");
    }
}

/// The name a call's result takes carries the argument out with it, however
/// many names are in between.
#[test]
fn test_ffi_string_an_argument_leaves_with_the_name_its_call_gave_it() {
    for body in [
        "let r = second(a, b); return r;",
        "let r = second(a, b); let q = r; return q;",
        "let r = second(a, b); let q = first(r, a); return q;",
        "var kept = \"\"; for (i of 0..2) { let r = second(a, b); kept = r; } return kept;",
        "let r = second(a, b); return f ? r : \"none\";",
        "let l = Line { src: b }; return source(l);",
        "let l = Line { src: second(a, b) }; return l.src;",
    ] {
        assert_eq!(freed("string", body, &["a", "b"]), ["a"], "{body}");
    }
}

/// `super(…)` gives a text to the object under construction when the base keeps it.
#[test]
fn test_ffi_string_a_super_argument_is_freed_only_when_the_base_just_reads_it() {
    let cases = [
        ("a, b", vec!["b"]),
        ("first(a, b), b", vec!["b"]),
        ("a + b, b", vec!["a", "b"]),
        ("f ? a : b, b", vec![]),
    ];
    for (argument, kept_here) in cases {
        let program = tests::analyze_code_uninlined(&format!(
            "{CALLEES}class Base {{
    pub text : string;
    pub size : i32;
    Base(text : string, read : string) {{ self.text = text; self.size = read.length as i32; }}
}}
class Derived extends Base {{
    Derived(f : bool) {{
        let a = made(1);
        let b = made(2);
        super({argument});
    }}
}}
fn main() : i32 {{ let d = new Derived(true); return d.size; }}
"
        ));
        let constructor = "Derived::__ctor";
        assert_eq!(
            freed_in(&program, constructor, &["a", "b"]),
            kept_here,
            "{argument}"
        );
    }
}

/// A buffer read through the result and left behind is still this frame's.
#[test]
fn test_ffi_string_an_argument_whose_call_result_stays_is_freed() {
    for body in [
        "let r = second(a, b); return r.length as i32;",
        "return second(a, b).length as i32;",
        "println(second(a, b)); return 0;",
        "let l = Line { src: b }; return source(l).length as i32;",
        "let r = either(a, b, f); let q = r; return q.length as i32;",
        "let q = a; println(q); return q.length as i32;",
    ] {
        assert_eq!(freed("i32", body, &["a", "b"]), ["a", "b"], "{body}");
    }
}

/// A callee that builds its result hands back no argument.
#[test]
fn test_ffi_string_an_argument_of_a_call_that_copies_is_freed() {
    for body in [
        "return copied(a);",
        "let r = copied(b); return r;",
        "return first(copied(a), b);",
    ] {
        assert_eq!(freed("string", body, &["a", "b"]), ["a", "b"], "{body}");
    }
}

#[test]
fn test_ffi_string_an_argument_handed_back_into_a_longer_life_is_not_freed() {
    for body in [
        "var out = new Kept(); out.keep(second(a, b)); return 0;",
        "var out = new Kept(); out.keep(f ? b : \"none\"); return 0;",
        "var out = new Kept(); let r = second(a, b); out.keep(r); return 0;",
    ] {
        assert_eq!(freed("i32", body, &["a", "b"]), ["a"], "{body}");
    }
}

/// A store into an object keeps every string the stored value reads: `a` leaks
/// here, which is the side the walk errs on.
#[test]
fn test_ffi_string_a_call_result_stored_in_an_object_frees_no_argument() {
    let body = "var out = new Kept(); out.s = second(a, b); return 0;";
    assert!(freed("i32", body, &["a", "b"]).is_empty());
}

/// A callee may build its result around the argument: the text leaves inside a
/// struct, an enum, an array or a tuple.
#[test]
fn test_ffi_string_an_argument_that_leaves_inside_a_built_result_is_not_freed() {
    let cases = [
        ("Line", "return wrapped(b);"),
        ("Line", "return wrapped_twice(b);"),
        ("Line", "let l = wrapped(b); return l;"),
        ("Line", "return f ? wrapped(b) : Line { src: \"none\" };"),
        ("string", "let l = wrapped(b); return l.src;"),
        ("string", "let l = wrapped(b); let s = l.src; return s;"),
        ("string", "return source(wrapped(b));"),
        ("string", "let p = paired(b); return p.0;"),
        ("Word", "return worded(b);"),
        ("string[]", "return listed(b);"),
        ("string[]", "return added([\"x\"], b);"),
        ("string", "return added([\"x\"], b)[1];"),
        ("(string, i32)", "return paired(b);"),
    ];
    for (result, body) in cases {
        assert_eq!(freed(result, body, &["a", "b"]), ["a"], "{body}");
    }
}

/// A concatenation of arrays copies the pointer of each string: the new array holds the
/// text of every name put in it, directly or through an array of this frame.
#[test]
fn test_ffi_string_a_name_put_in_a_joined_array_is_not_freed() {
    let bodies = [
        "return [...[\"x\"], b];",
        "return [b, ...[\"x\"]];",
        "let row : string[] = [\"x\"]; let all : string[] = [...row, b]; return all;",
        "let row : string[] = [\"x\"]; let last : string[] = [b]; return row + last;",
        "let row : string[] = [\"x\"]; return [...row, f ? b : \"none\"];",
    ];
    for body in bodies {
        assert_eq!(freed("string[]", body, &["a", "b"]), ["a"], "{body}");
    }
}

/// A number computed from a text and put in an array holds nothing of the text.
#[test]
fn test_ffi_string_a_name_measured_into_an_array_is_freed() {
    let bodies = [
        "let row : i64[] = [1 as i64]; return [...row, b.length];",
        "return [a.length, b.length];",
    ];
    for body in bodies {
        assert_eq!(freed("i64[]", body, &["a", "b"]), ["a", "b"], "{body}");
    }
}

#[test]
fn test_ffi_string_an_argument_inside_a_result_that_stays_or_copies_is_freed() {
    let cases = [
        ("i32", "let l = wrapped(b); return l.src.length as i32;"),
        ("i32", "return wrapped(b).src.length as i32;"),
        ("i32", "let p = paired(b); return p.1;"),
        ("Line", "return wrapped_copy(b);"),
    ];
    for (result, body) in cases {
        assert_eq!(freed(result, body, &["a", "b"]), ["a", "b"], "{body}");
    }
}
