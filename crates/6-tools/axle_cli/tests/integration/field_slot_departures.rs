//! An object that leaves a slot of an array field has one owner: whoever took it.
//!
//! The holder's destructor walks the slots of the field, so an object given away from
//! one must be left out of that walk. Each case takes an object out by another door,
//! lets the holder end, fills the freed blocks, then reads the object: a second release
//! aborts, and an object released early answers with another number.
//!
//! Every case runs over the four holders of such a field, `T[]` and `T[N]` in a class
//! and in a struct. They are held to their answers and not to their balance: the
//! objects left in the other slots leak.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};

/// The number the object taken out holds.
const KEPT: i32 = 5;

const PRELUDE: &str = r#"
class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { self.v = -7; }
}

class Cell {
    pub node : Node;
    Cell() { self.node = new Node(1); }
}

@inline(never)
fn eat(own n : Node) : i32 { return n.v; }

/// Takes back the blocks a release left, so that a dangling read is seen.
fn churn() : i32 {
    var t = 0;
    for i of 0..20 {
        let z = new Node(40 + i);
        t = t + z.v;
    }
    return t;
}
"#;

/// Hands back an object that stays in its slot; written after `Hold`, which it reads.
const ACCESSOR: &str = "@inline(never)
fn first(h : Hold) : Node { return h.nodes[0]; }";

/// A holder of an array field, and how one is made.
struct Holder {
    tag: &'static str,
    declaration: &'static str,
    made: &'static str,
}

const HOLDERS: [Holder; 4] = [
    Holder {
        tag: "class_growable",
        declaration: "class Hold { pub nodes : Node[]; Hold() { self.nodes = [new Node(5), new Node(6)]; } }",
        made: "new Hold()",
    },
    Holder {
        tag: "class_fixed",
        declaration: "class Hold { pub nodes : Node[2]; Hold() { self.nodes = [new Node(5), new Node(6)]; } }",
        made: "new Hold()",
    },
    Holder {
        tag: "struct_growable",
        declaration: "struct Hold { nodes : Node[] }",
        made: "Hold { nodes: [new Node(5), new Node(6)] }",
    },
    Holder {
        tag: "struct_fixed",
        declaration: "struct Hold { nodes : Node[2] }",
        made: "Hold { nodes: [new Node(5), new Node(6)] }",
    },
];

/// `take` receives a `Cell` and ends the life of the holder it makes, `$H`; the object
/// left in the cell still reads [`KEPT`].
fn assert_the_cell_keeps_it(tag: &str, take: &str) {
    let main = "fn main() : i32 {
    var c = new Cell();
    take(mut c);
    churn();
    return c.node.v;
}";
    assert_kept(tag, &format!("{take}\n{main}"));
}

fn assert_kept(tag: &str, program: &str) {
    for holder in &HOLDERS {
        let program = program.replace("$H", holder.made);
        let source = format!("{PRELUDE}\n{}\n{ACCESSOR}\n{program}\n", holder.declaration);
        for level in [OptLevel::O0, OptLevel::O2] {
            let name = format!("field_slot_{tag}_{}", holder.tag);
            let (code, stderr) =
                build_source_and_run_at(&source, AllocCounter::Uncounted, &name, level);
            assert_eq!(code, Some(KEPT), "{name} at {level:?}\n{stderr}");
        }
    }
}

#[test]
fn test_field_slot_given_to_an_own_parameter_is_released_once() {
    assert_kept(
        "own",
        "fn job() : i32 { var h = $H; let v = eat(own h.nodes[0]); churn(); return v; }
fn main() : i32 { let v = job(); churn(); return v; }",
    );
}

#[test]
fn test_field_slot_stored_in_a_longer_lived_object_outlives_its_holder() {
    assert_the_cell_keeps_it(
        "stored",
        "fn take(mut c : Cell) : void { let h = $H; c.node = h.nodes[0]; }",
    );
}

#[test]
fn test_field_slot_named_then_stored_outlives_its_holder() {
    assert_the_cell_keeps_it(
        "named",
        "fn take(mut c : Cell) : void { let h = $H; let n = h.nodes[0]; c.node = n; }",
    );
}

#[test]
fn test_field_slot_handed_back_by_an_accessor_outlives_its_holder() {
    assert_the_cell_keeps_it(
        "accessor",
        "fn take(mut c : Cell) : void { let h = $H; c.node = first(h); }",
    );
}

#[test]
fn test_field_slot_picked_by_a_choice_outlives_its_holder() {
    assert_the_cell_keeps_it(
        "choice",
        "fn take(mut c : Cell) : void { let h = $H; c.node = c.node.v == 1 ? h.nodes[0] : new Node(9); }",
    );
}

#[test]
fn test_field_slot_bound_by_a_loop_outlives_its_holder() {
    assert_the_cell_keeps_it(
        "loop",
        "fn take(mut c : Cell) : void {
    let h = $H;
    for (n of h.nodes) { if (n.v == 5) { c.node = n; } }
}",
    );
}

/// The slots of one object's array go into the same field of another: two holders of
/// one type, whose destructors would both release the objects.
#[test]
fn test_field_slots_copied_into_the_same_field_of_another_object_are_released_once() {
    let source = format!(
        "{PRELUDE}
class Hold {{ pub nodes : Node[]; Hold() {{ self.nodes = [new Node(5), new Node(6)]; }} }}
fn share(mut to : Hold, from : Hold) : void {{
    var copy = new Node[2];
    for i of 0..2 {{ copy[i] = from.nodes[i]; }}
    to.nodes = copy;
}}
fn fill(mut to : Hold) : void {{ let from = new Hold(); share(mut to, from); }}
fn main() : i32 {{ var h = new Hold(); fill(mut h); churn(); return h.nodes[0].v; }}
"
    );
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(
            &source,
            AllocCounter::Uncounted,
            "field_slot_same_field",
            level,
        );
        assert_eq!(code, Some(KEPT), "at {level:?}\n{stderr}");
    }
}
