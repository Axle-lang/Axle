//! Which index gets a name ahead of the statement that empties its slot.

use axle_hir_core::naming;

use crate::tests::{analyze_code_uninlined, user_fn};

const PRELUDE: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }
class Shelf { pub nodes : Node[]; Shelf() { self.nodes = new Node[4]; } }
fn size(a : Node[]) : i32 { return a.length as i32 - 1; }
fn next(i : i32) : i32 { return i + 1; }
";

/// How many indices of `job` with `body` are worked out ahead of a statement.
fn named_indices(result: &str, body: &str) -> usize {
    let source = format!("{PRELUDE}fn job(n : i32) : {result} {{ {body} }}");
    let program = analyze_code_uninlined(&source);
    user_fn(&program, "job")
        .locals
        .iter()
        .filter(|local| local.name.starts_with(naming::OWN_OPERAND_TEMP_PREFIX))
        .count()
}

/// An index that calls, counts, may trap or reads memory cannot be spelled twice.
#[test]
fn test_emptied_slot_names_an_index_that_cannot_be_read_twice() {
    for index in ["next(n)", "j++", "ix[0]", "n / m", "next(next(n))"] {
        let body = format!(
            "var a = new Node[4]; var j = 0; let ix = [2]; let m = n + j + ix[0]; \
             drop a[{index}]; return m + j;"
        );
        assert_eq!(named_indices("i32", &body), 1, "{index}");
    }
}

/// A name, a constant and arithmetic over them already name one slot.
#[test]
fn test_emptied_slot_leaves_an_index_that_can_be_read_twice() {
    for index in ["0", "n", "n + 1"] {
        let body = format!("var a = new Node[4]; drop a[{index}]; return 0;");
        assert_eq!(named_indices("i32", &body), 0, "{index}");
    }
}

/// A returned object leaves its slot; a returned number stays in it.
#[test]
fn test_emptied_slot_of_a_return_is_an_object_slot() {
    let objects = "let a = new Node[4]; return a[next(n)];";
    assert_eq!(named_indices("Node", objects), 1);
    let numbers = "let a = new i32[4]; return a[next(n)];";
    assert_eq!(named_indices("i32", numbers), 0);
}

/// The array of a field is emptied by a `drop`, and keeps an object it lends.
#[test]
fn test_emptied_slot_of_the_array_of_a_field_is_a_dropped_one() {
    let dropped = "var s = new Shelf(); drop s.nodes[next(n)]; return 0;";
    assert_eq!(named_indices("i32", dropped), 1);
}

/// The name is made where the `drop` runs, whatever holds the statement.
#[test]
fn test_emptied_slot_is_reached_wherever_the_drop_stands() {
    let places = [
        "defer drop a[next(n)];",
        "defer { drop a[next(n)]; }",
        "if (n > 0) { drop a[next(n)]; }",
        "for i of 0..n { drop a[next(i)]; }",
        "match n { 0 => { drop a[next(n)]; }, _ => {} }",
    ];
    for place in places {
        let body = format!("let a = new Node[4]; {place} return 0;");
        assert_eq!(named_indices("i32", &body), 1, "{place}");
    }
}

/// The index would run before the array is read, and gives its name another one.
#[test]
fn test_emptied_slot_declines_an_array_the_index_replaces() {
    let body = "var a = new Node[4]; drop a[size(a = new Node[2])]; return 0;";
    assert_eq!(named_indices("i32", body), 0);
}

/// A read of one field of an element takes nothing out of its slot.
#[test]
fn test_emptied_slot_of_a_field_read_from_an_element_is_left_alone() {
    let body = "var a = new Node[4]; let x = a[next(n)].v; return x;";
    assert_eq!(named_indices("i32", body), 0);
    let twin = "var a = new Node[4]; drop a[next(n)]; return 0;";
    assert_eq!(named_indices("i32", twin), 1);
}
