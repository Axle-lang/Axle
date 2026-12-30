//! A caller builds an array, lends it to one function and ends. Its release walks the slots
//! exactly when that function keeps none of the objects.

use crate::tests::{self, FreeArrays};

const SHAPES: &str = "\
class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() { print(self.v); } }
class Plain { pub v : i32; Plain(v : i32) { self.v = v; } }
class Hold { pub node : Node; Hold() { self.node = new Node(0); } }
trait Reader { fn read(self, a : Node[]) : i32; }
@inline(never)
fn made(v : i32) : Node { return new Node(v); }
@inline(never)
fn look(a : Node[]) : i32 { return a[0].v + a.length as i32; }
";

/// Whether the array `work` makes and hands to `lend` is released with its objects, among
/// `functions`.
fn objects_released(functions: &str, lend: &str) -> bool {
    let work = format!(
        "fn work(k : i32) : i32 {{
    var a : Node[] = new Node[2];
    a[0] = made(k);
    a[1] = made(k + 1);
    {lend}
}}
fn main() : i32 {{ return work(1); }}"
    );
    let program = tests::analyze_code_uninlined(&format!("{SHAPES}{functions}\n{work}"));
    FreeArrays::of(&program, "work").walking == 1
}

fn all_released(cases: &[(&str, &str)]) {
    for (functions, lend) in cases {
        assert!(objects_released(functions, lend), "{functions} / {lend}");
    }
}

fn none_released(cases: &[(&str, &str)]) {
    for (functions, lend) in cases {
        assert!(!objects_released(functions, lend), "{functions} / {lend}");
    }
}

#[test]
fn test_lent_array_a_function_that_only_looks_leaves_the_objects() {
    all_released(&[
        ("", "return look(a);"),
        (
            "fn count(a : Node[]) : i32 { return a.length as i32; }",
            "return count(a);",
        ),
        (
            "fn sum(a : Node[]) : i32 { var s = 0; for i of 0..a.length { let n = a[i]; s += n.v; } return s; }",
            "return sum(a) + look(a);",
        ),
        (
            "fn each(a : Node[]) : i32 { var s = 0; for (n of a) { s += n.v; } return s; }",
            "return each(a);",
        ),
        (
            "class Tool { Tool() {} pub fn read(self, k : i32, a : Node[]) : i32 { return a[k].v; } }",
            "let t = new Tool(); return t.read(1, a);",
        ),
    ]);
}

/// The slot holds the new object afterwards, and the caller's release finds it there.
#[test]
fn test_lent_array_a_function_that_fills_a_slot_leaves_the_objects() {
    all_released(&[
        (
            "fn fill(mut a : Node[]) : void { a[0] = made(7); }",
            "fill(mut a); return look(a);",
        ),
        (
            "fn touch(mut a : Node[]) : void { a[0].v = 9; }",
            "touch(mut a); return look(a);",
        ),
    ]);
}

/// The result is a part of the array: looked at here, it leaves nothing behind.
#[test]
fn test_lent_array_a_result_that_is_looked_at_leaves_the_objects() {
    let first = "@inline(never) fn first(a : Node[]) : Node { return a[0]; }";
    all_released(&[
        (first, "return first(a).v;"),
        (first, "let n = first(a); return n.v + look(a);"),
    ]);
    none_released(&[(
        "@inline(never) fn first(a : Node[]) : Node { return a[0]; }
class Keep { pub node : Node; Keep(own n : Node) { self.node = n; } }",
        "var b : Node[] = new Node[1]; b[0] = first(a); return b[0].v;",
    )]);
}

#[test]
fn test_lent_array_a_function_that_parks_an_object_is_refused() {
    none_released(&[
        (
            "fn park(a : Node[], mut b : Node[]) : void { b[0] = a[0]; }",
            "var b : Node[] = new Node[1]; b[0] = made(5); park(a, mut b); return 0;",
        ),
        (
            "fn double(mut a : Node[]) : void { a[1] = a[0]; }",
            "double(mut a); return 0;",
        ),
    ]);
}

/// A recursion that parks nothing refutes nothing; one that parks in the end refutes every
/// parameter that reaches it.
#[test]
fn test_lent_array_a_parameter_lent_on_answers_as_the_last_one() {
    all_released(&[
        (
            "fn down(a : Node[], k : i32) : i32 { if (k == 0) { return a[0].v; } return down(a, k - 1); }",
            "return down(a, 3);",
        ),
        (
            "fn even(a : Node[], k : i32) : i32 { if (k == 0) { return a[0].v; } return odd(a, k - 1); }
fn odd(a : Node[], k : i32) : i32 { if (k == 0) { return a[1].v; } return even(a, k - 1); }",
            "return even(a, 3);",
        ),
    ]);
    none_released(&[(
        "fn even(mut a : Node[], k : i32) : i32 { if (k == 0) { return a[0].v; } return odd(mut a, k - 1); }
fn odd(mut a : Node[], k : i32) : i32 { a[1] = a[0]; if (k == 0) { return 1; } return even(mut a, k - 1); }",
        "return even(mut a, 3);",
    )]);
}

/// Every body the slot can run is asked.
#[test]
fn test_lent_array_a_trait_call_answers_for_all_its_bodies() {
    let looking =
        "class One : Reader { One() {} fn read(self, a : Node[]) : i32 { return a[0].v; } }
class Two : Reader { Two() {} fn read(self, a : Node[]) : i32 { return a[1].v; } }
fn ask(r : Reader, a : Node[]) : i32 { return r.read(a); }";
    all_released(&[(looking, "let one = new One(); return ask(one, a);")]);
}

/// Nothing tells how long the array is read.
#[test]
fn test_lent_array_a_function_value_is_refused() {
    none_released(&[("", "let f : (Node[]) => i32 = look; return f(a);")]);
}

#[test]
fn test_lent_array_a_class_without_a_drop_is_freed_too() {
    let program = tests::analyze_code_uninlined(&format!(
        "{SHAPES}
@inline(never)
fn count(a : Plain[]) : i32 {{ return a.length as i32; }}
fn work() : i32 {{
    var a : Plain[] = new Plain[2];
    for i of 0..2 {{ a[i] = new Plain(3); }}
    return count(a);
}}
fn main() : i32 {{ return work(); }}"
    ));
    assert_eq!(FreeArrays::of(&program, "work").walking, 1);
}
