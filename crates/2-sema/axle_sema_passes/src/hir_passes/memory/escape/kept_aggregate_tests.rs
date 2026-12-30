//! A struct literal or an enum value handed to an `own` constructor parameter
//! leaves what it carries to the object built: the destructor of that object
//! frees each carried allocation with the allocator, so none of them may land
//! in the frame's arena.

use super::tests::{tiers, HEAP, STACK};
use crate::tests::{analyze_code, user_fn};

/// The label [`tiers`] gives an arena allocation.
const ARENA: &str = "arena";

const KEPT: &str = "\
class Log { pub n : i32 = 0; }
class Node {
    pub v : i32;
    log : Shared<Log>;
    Node(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
enum Slot { Empty, Full(Node) }
struct Pair { s : Slot, k : i32 }
struct Boxed { n : Node, k : i32 }
class Other {
    pub t : Slot;
    Other(own s : Slot) { self.t = s; }
}
class OtherPair {
    pub p : Pair;
    OtherPair(own p : Pair) { self.p = own p; }
}
class OtherBoxed {
    pub b : Boxed;
    OtherBoxed(own b : Boxed) { self.b = own b; }
}
class Reader {
    pub k : i32 = 0;
    Reader(s : Slot) {
        match (s) {
            Slot::Full(n) => { self.k = n.v; }
            Slot::Empty => { self.k = 0; }
        }
    }
}
fn payload_in_place(log : Shared<Log>) : i32 {
    let o : Other = new Other(Slot::Full(new Node(1, log)));
    return 1;
}
fn payload_through_a_local(log : Shared<Log>) : i32 {
    let s : Slot = Slot::Full(new Node(1, log));
    let o : Other = new Other(s);
    return 1;
}
fn payload_in_a_struct(log : Shared<Log>) : i32 {
    let o : OtherPair = new OtherPair(Pair { s: Slot::Full(new Node(1, log)), k: 2 });
    return 1;
}
fn field_of_a_struct(log : Shared<Log>) : i32 {
    let o : OtherBoxed = new OtherBoxed(Boxed { n: new Node(1, log), k: 2 });
    return 1;
}
fn payload_lent(log : Shared<Log>) : i32 {
    let o : Reader = new Reader(Slot::Full(new Node(1, log)));
    return o.k;
}
fn main() : i32 { return 0; }
";

/// The tier of every allocation in function `name` of [`KEPT`].
fn tiers_of(name: &str) -> Vec<&'static str> {
    let program = analyze_code(KEPT).expect("the fixture compiles");
    tiers(user_fn(&program, name))
}

/// `Other`'s destructor releases the payload it was handed: the object stays
/// in the frame, the payload on the heap.
#[test]
fn test_escape_enum_payload_handed_to_an_own_constructor_parameter_stays_on_the_heap() {
    assert_eq!(tiers_of("payload_in_place"), vec![STACK, HEAP]);
}

/// The same payload reaches the constructor through a binding.
#[test]
fn test_escape_enum_payload_handed_through_a_local_stays_on_the_heap() {
    assert_eq!(tiers_of("payload_through_a_local"), vec![HEAP, STACK]);
}

/// A struct literal carries its enum field's payload to the keeper.
#[test]
fn test_escape_enum_payload_inside_a_kept_struct_literal_stays_on_the_heap() {
    assert_eq!(tiers_of("payload_in_a_struct"), vec![STACK, HEAP]);
}

/// A struct literal carries its object field to the keeper.
#[test]
fn test_escape_object_field_of_a_kept_struct_literal_stays_on_the_heap() {
    assert_eq!(tiers_of("field_of_a_struct"), vec![STACK, HEAP]);
}

/// Control: a constructor that only reads the enum keeps nothing, so the
/// payload dies with the frame and the arena may take it — the rule above is
/// the keeping, not the enum. The enum takes a name ahead of the constructor, and its
/// payload is made with it.
#[test]
fn test_escape_enum_payload_lent_to_a_reading_constructor_joins_the_arena() {
    assert_eq!(tiers_of("payload_lent"), vec![ARENA, STACK]);
}
