//! A struct literal pins to the heap the fields it takes over, and leaves the
//! values it only carries to go where the literal goes.

use super::tests::tiers;
use crate::tests::{analyze_code, user_fn};

const HEAP: &str = "heap";
const STACK: &str = "stack";

const PAIRS: &str = "\
class Node {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
}
struct Pair {
    a : Node;
    k : i32 = 0;
}
fn fresh(n : i32) : i32 {
    let p : Pair = Pair { a: new Node(n), k: 1 };
    return p.k;
}
fn named(n : i32) : i32 {
    let node : Node = new Node(n);
    let p : Pair = Pair { a: node, k: 1 };
    return p.k;
}
fn give(n : i32) : Pair {
    let node : Node = new Node(n);
    let p : Pair = Pair { a: node, k: 1 };
    return p;
}
fn give_in_place(n : i32) : Pair {
    let node : Node = new Node(n);
    return Pair { a: node, k: 2 };
}
fn main() : i32 { return fresh(1) + named(1) + give(1).k + give_in_place(1).k - 5; }
";

/// The tier of every allocation in function `name` of [`PAIRS`].
fn tiers_of(name: &str) -> Vec<&'static str> {
    let program = analyze_code(PAIRS).expect("the fixture compiles");
    tiers(user_fn(&program, name))
}

/// The literal releases what it took over with itself, by the heap's free.
#[test]
fn test_escape_struct_literal_field_allocated_in_it_stays_on_the_heap() {
    assert_eq!(tiers_of("fresh"), vec![HEAP]);
}

/// The literal only carries `node`; the struct stays in its frame, so the
/// object stays there too and its own name releases it.
#[test]
fn test_escape_struct_literal_carrying_a_name_in_its_frame_is_stack_promoted() {
    assert_eq!(tiers_of("named"), vec![STACK]);
}

/// A struct that leaves takes what it carries with it: through the binding it
/// was written into, and in place.
#[test]
fn test_escape_struct_literal_carrying_a_name_out_of_its_frame_stays_on_the_heap() {
    assert_eq!(tiers_of("give"), vec![HEAP]);
    assert_eq!(tiers_of("give_in_place"), vec![HEAP]);
}
