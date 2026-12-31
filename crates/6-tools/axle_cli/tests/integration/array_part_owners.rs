//! What is read out of an array's objects has one owner, wherever it goes next.
//!
//! `h.n = pick(a[0])` gives the holder an object that lies inside one the array
//! releases. The array's own release must then stand back, and so must a store that
//! overwrites the slot while a name still reaches the old object. Each case keeps
//! such a part, fills the freed blocks, then reads it: a second release aborts, and a
//! part released early answers with another number.
//!
//! These programs are held to their answers and not to their balance: standing back
//! is a leak.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};

const PRELUDE: &str = r#"
use std::concurrent::AtomicI32;
class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { self.v = -7; }
}

class Cell {
    pub item : Node;
    Cell(v : i32) { self.item = new Node(v); }
    drop() { }
}

class Hold {
    pub n : Node;
    Hold() { self.n = new Node(1); }
}

struct Pair { pub n : Node; }

fn pick(c : Cell) : Node { return c.item; }

fn first(pairs : Pair[]) : Node { return pairs[0].n; }

/// Holds an object of the array across a wait, and says when it does.
fn heldAcrossAWait(pairs : Pair[], holding : AtomicI32) : i32 {
    let n = pairs[0].n;
    holding.set(1);
    await spawn sleep(30);
    return n.v;
}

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

/// The number the part read out of the array holds.
const KEPT: i32 = 5;

/// A program that reads the part back through `body` exits with [`KEPT`].
fn assert_kept(tag: &str, body: &str) {
    let source = format!("{PRELUDE}\nfn main() : i32 {{\n{body}\n}}\n");
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(
            &source,
            AllocCounter::Uncounted,
            &format!("array_part_{tag}"),
            level,
        );
        assert_eq!(code, Some(KEPT), "{tag} at {level:?}\n{stderr}");
    }
}

/// `h.n` receives a part of an array of cells that ends before `h` does.
fn assert_kept_by_the_holder(tag: &str, gift: &str) {
    let body = format!(
        "var h = new Hold();
         if (true) {{
             let a = new Cell[1 as i64];
             a[0] = new Cell(5);
             {gift}
         }}
         churn();
         return h.n.v;"
    );
    assert_kept(tag, &body);
}

#[test]
fn test_part_of_an_element_stored_in_a_field_is_released_once() {
    assert_kept_by_the_holder("field", "h.n = a[0].item;");
}

#[test]
fn test_part_handed_back_by_a_call_and_stored_in_a_field_is_released_once() {
    assert_kept_by_the_holder("call", "h.n = pick(a[0]);");
}

#[test]
fn test_part_named_before_it_is_stored_in_a_field_is_released_once() {
    assert_kept_by_the_holder("named_field", "let k = a[0].item; h.n = k;");
    assert_kept_by_the_holder("named_call", "let k = pick(a[0]); h.n = k;");
}

#[test]
fn test_part_stored_in_a_longer_lived_array_is_still_there() {
    for (tag, part) in [("slot_field", "a[0].item"), ("slot_call", "pick(a[0])")] {
        assert_kept(
            tag,
            &format!(
                "let kept = new Node[1 as i64];
                 if (true) {{
                     let a = new Cell[1 as i64];
                     a[0] = new Cell(5);
                     kept[0] = {part};
                 }}
                 churn();
                 return kept[0].v;"
            ),
        );
    }
}

#[test]
fn test_part_handed_back_by_a_call_outlives_the_overwritten_slot() {
    assert_kept(
        "overwritten",
        "let a = new Pair[1 as i64];
         a[0] = Pair { n: new Node(5) };
         let n = first(a);
         a[0] = Pair { n: new Node(9) };
         churn();
         return n.v;",
    );
}

/// The launcher overwrites the slot while the task still names the object it held.
#[test]
fn test_object_a_task_holds_outlives_the_overwritten_slot() {
    assert_kept(
        "task",
        "let a = new Pair[1 as i64];
         a[0] = Pair { n: new Node(5) };
         let holding = new AtomicI32(0);
         let task = spawn heldAcrossAWait(a, holding);
         while (holding.get() == 0) { sleep(1); }
         a[0] = Pair { n: new Node(9) };
         churn();
         return await task;",
    );
}
