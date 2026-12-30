//! The shapes an object leaves a slot by, and those that leave it in place.

use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_passes::memory::drop_insertion::ProgramCallees;
use crate::tests::analyze_code_uninlined;

use super::*;

const TYPES: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } }
class Cell { pub node : Node; Cell() { self.node = new Node(0); } }
class Two { pub nodes : Node[2]; Two() { self.nodes = [new Node(1), new Node(2)]; } }
class Many { pub nodes : Node[]; Many() { self.nodes = [new Node(1), new Node(2)]; } }
fn eat(own n : Node) : i32 { return n.v; }
fn look(n : Node) : i32 { return n.v; }
";

/// The fields the program `source` completes takes an object out of, by name.
fn departed(source: &str) -> Vec<String> {
    let program = analyze_code_uninlined(&format!("{TYPES}{source}"));
    let facts = OwnershipFacts::build(&program);
    let callees = ProgramCallees::solved_returns(&program, &facts);
    let mut fields: Vec<String> = slot_departures(&program, callees.returns())
        .into_iter()
        .map(|left| {
            let owner = program.type_def(left.field.origin);
            owner.field_path(left.field.index)
        })
        .collect();
    fields.sort();
    fields.dedup();
    fields
}

/// `body` run beside a cell `c` and a `class` object `t`.
fn running(class: &str, body: &str) -> String {
    format!("fn job() : void {{ var c = new Cell(); var t = new {class}(); {body} }}")
}

/// A `T[N]` and a `T[]` obey one rule: `body` runs over each.
fn assert_both_depart(body: &str) {
    for class in ["Two", "Many"] {
        let source = running(class, body);
        assert_eq!(departed(&source), [format!("{class}.nodes")], "{source}");
    }
}

fn assert_none_departs(body: &str) {
    for class in ["Two", "Many"] {
        let source = running(class, body);
        assert_eq!(departed(&source), Vec::<String>::new(), "{source}");
    }
}

#[test]
fn test_slot_departures_an_object_given_to_an_own_parameter_leaves() {
    assert_both_depart("eat(own t.nodes[0]);");
}

#[test]
fn test_slot_departures_an_object_stored_in_another_object_leaves() {
    assert_both_depart("c.node = t.nodes[0];");
}

#[test]
fn test_slot_departures_a_name_carries_the_object_away() {
    assert_both_depart("let n = t.nodes[1]; c.node = n;");
}

#[test]
fn test_slot_departures_a_loop_variable_carries_the_object_away() {
    assert_both_depart("for (n of t.nodes) { c.node = n; }");
}

#[test]
fn test_slot_departures_either_side_of_a_choice_may_leave() {
    assert_both_depart("c.node = c.node.v > 0 ? new Node(4) : t.nodes[0];");
}

#[test]
fn test_slot_departures_an_object_only_read_stays() {
    assert_none_departs("let n = t.nodes[0]; look(n); look(t.nodes[1]); c.node.v = n.v;");
}

#[test]
fn test_slot_departures_a_dropped_slot_is_emptied_and_stays() {
    assert_none_departs("drop t.nodes[0];");
}

/// The accessor alone gives nothing away: what its caller does with the object counts.
#[test]
fn test_slot_departures_an_accessor_result_leaves_where_its_caller_gives_it() {
    let accessor = "class Bag {
    pub nodes : Node[2];
    Bag() { self.nodes = [new Node(1), new Node(2)]; }
    pub fn first(self) : Node { return self.nodes[0]; }
}
";
    let looked = format!("{accessor}fn job(b : Bag) : i32 {{ return look(b.first()); }}");
    assert_eq!(departed(&looked), Vec::<String>::new());

    let kept = format!("{accessor}fn job(mut c : Cell, b : Bag) : void {{ c.node = b.first(); }}");
    assert_eq!(departed(&kept), ["Bag.nodes"]);
}

/// The callee names no field: the field is the one its caller lent.
#[test]
fn test_slot_departures_a_callee_gives_away_a_slot_of_a_lent_array() {
    let source = "fn keep(mut c : Cell, a : Node[]) : void { c.node = a[1]; }
fn job(mut c : Cell, t : Many) : void { keep(mut c, t.nodes); }";
    assert_eq!(departed(source), ["Many.nodes"]);
}

/// Growing an array copies its slots into a new buffer the same field takes.
#[test]
fn test_slot_departures_a_field_refilled_with_its_own_objects_keeps_them() {
    let source = "class Stack {
    items : Node[];
    Stack() { self.items = new Node[2]; }
    pub fn grow(mut self) : void {
        var bigger = new Node[4];
        for i of 0..2 { bigger[i] = self.items[i]; }
        self.items = bigger;
    }
}";
    assert_eq!(departed(source), Vec::<String>::new());
}

#[test]
fn test_slot_departures_a_field_filled_with_the_objects_of_another_takes_them() {
    let source = "class Spare {
    pub nodes : Node[];
    Spare() { self.nodes = new Node[2]; }
    pub fn take(mut self, two : Two) : void {
        var copy = new Node[2];
        copy[0] = two.nodes[0];
        self.nodes = copy;
    }
}";
    assert_eq!(departed(source), ["Two.nodes"]);
}

/// The same field of two objects is two arrays, and both would release the objects.
#[test]
fn test_slot_departures_the_same_field_of_another_object_is_another_array() {
    let copied = "var copy = new Node[2];
        for i of 0..2 { copy[i] = b.nodes[i]; }";
    let between_names =
        format!("fn job(mut a : Many, b : Many) : void {{ {copied} a.nodes = copy; }}");
    assert_eq!(departed(&between_names), ["Many.nodes"]);

    let into_self = format!(
        "class Bag {{
    pub nodes : Node[];
    Bag() {{ self.nodes = new Node[2]; }}
    pub fn share(mut self, b : Bag) : void {{ {copied} self.nodes = copy; }}
}}"
    );
    assert_eq!(departed(&into_self), ["Bag.nodes"]);
}

/// The slot written has two holders, so its field releases nothing: the field it was
/// read out of still must, unless another object owns it and may end first.
#[test]
fn test_slot_departures_two_fields_of_one_object_leave_the_object_to_the_first() {
    let class = |copied: &str| {
        format!(
            "class Bag {{
    pub nodes : Node[];
    shown : Node[];
    Bag() {{ self.nodes = [new Node(1)]; self.shown = new Node[1]; }}
    pub fn show(mut self, other : Bag) : void {{ self.shown[0] = {copied}; }}
}}"
        )
    };
    assert_eq!(departed(&class("self.nodes[0]")), Vec::<String>::new());
    assert_eq!(departed(&class("other.nodes[0]")), ["Bag.nodes"]);
}

/// The receiver of a call that hands back a part of it is not given away itself.
#[test]
fn test_slot_departures_a_part_handed_back_leaves_its_holder_in_place() {
    let source = "class Shelf { pub cells : Cell[]; Shelf() { self.cells = [new Cell()]; } }
fn inside(c : Cell) : Node { return c.node; }
fn job(mut c : Cell, s : Shelf) : void { c.node = inside(s.cells[0]); }";
    assert_eq!(departed(source), Vec::<String>::new());
}

/// A count travels with a `Shared`: every holder releases its own.
#[test]
fn test_slot_departures_a_counted_handle_never_leaves() {
    let source = "class Pool { pub all : Shared<Node>[2]; Pool() { self.all = [share new Node(1), share new Node(2)]; } }
class Keeper { pub one : Shared<Node>; Keeper(p : Pool) { self.one = p.all[0]; } }";
    assert_eq!(departed(source), Vec::<String>::new());
}
