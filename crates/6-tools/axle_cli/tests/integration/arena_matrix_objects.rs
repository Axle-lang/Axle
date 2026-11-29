//! The arena matrix, class instances per round: where an object's `drop()` lands
//! when it is built per iteration, lent, handed over, returned or moved into a
//! container.
//!
//! The same object takes a different tier by what its function does with it, and
//! the observable difference between tiers is *when* its `drop()` runs. Written
//! as a digit sequence in a shared log, a drop at the end of each iteration
//! reads `123` where one deferred to the function's rewind reads `321`, so the
//! tier is read through the program's own output as well as through the module.
//!
//! The per-iteration cases state only what holds on every tier (each round's
//! object is gone before the next begins); the arena-specific order is the
//! finalizer file's. A control that must leave the arena states the opposite
//! outcome: an `own` callee drops at the call, a returned object at its holder's
//! scope, a container's element with the container.

use super::arena_matrix_support::{assert_drop_count_off_the_heap, assert_guarded_drop_count};

/// A class that reads its argument's field and keeps nothing of it: the
/// argument is a borrowed temporary of the construction.
const HOLDER_CLASS: &str = "
class Holder {
    pub n : i32;
    constructor(t : Tag) { self.n = t.v; }
}
";

/// Each round builds a `Holder` around a fresh `Tag` that only the construction
/// borrows. The `Tag` of round `i` is gone before round `i + 1` starts, so the
/// digits append `1, 2, 3`: `123`. The body neither calls the allocator nor
/// releases to it, whichever of the stack and the arena holds the tag.
#[test]
fn test_arena_object_per_iteration_borrowed_argument_drops_each_round() {
    let scenario = format!(
        "{HOLDER_CLASS}
fn scenario(mut log : Shared<Log>) : void {{
    var acc : i32 = 0;
    for (i of 1..4) {{
        let h : Holder = new Holder(new Tag(i, log));
        acc = acc + h.n;
    }}
    expect_eq(mut log, acc, 6);
}}
"
    );
    assert_drop_count_off_the_heap("am_obj_per_iteration", 123, &scenario);
}

/// Two nested loops. Per outer round: an object `o` built first (`Tag(9)`), then
/// the inner rounds' tags `1`, `2`, each gone at the end of its inner round, then
/// `o` at the end of the outer round: `1, 2, 9`. Three outer rounds:
/// `129129129`. An inner loop that did not rewind its own rounds would hand its
/// tags to the outer round's end, after `o`'s registration: `2, 1, 9` per round,
/// `219219219`.
#[test]
fn test_arena_object_nested_loops_each_drop_at_their_own_round_end() {
    let scenario = format!(
        "{HOLDER_CLASS}
fn scenario(log : Shared<Log>) : void {{
    for (i of 0..3) {{
        let o : Tag = new Tag(9, log);
        for (j of 1..3) {{
            let h : Holder = new Holder(new Tag(j, log));
        }}
    }}
}}
"
    );
    assert_guarded_drop_count("am_obj_nested_loops", 129_129_129, &scenario);
}

/// An object lent to a callee that reads it and answers a number is dropped
/// with its round, not at the call and not at the function's end. Round `i` adds
/// `peek(t) + h.n = 2 * i`, so `acc = 2 + 4 + 6 = 12`; the digits are `123`.
#[test]
fn test_arena_object_lent_to_a_scalar_callee_drops_with_its_round() {
    let scenario = format!(
        "{HOLDER_CLASS}
fn peek(t : Tag) : i32 {{ return t.v; }}

fn scenario(mut log : Shared<Log>) : void {{
    var acc : i32 = 0;
    for (i of 1..4) {{
        let t : Tag = new Tag(i, log);
        let h : Holder = new Holder(t);
        acc = acc + peek(t) + h.n;
    }}
    expect_eq(mut log, acc, 12);
}}
"
    );
    assert_drop_count_off_the_heap("am_obj_lent_scalar", 123, &scenario);
}

/// An `own` callee takes the object and drops it when it returns, so the digit
/// is written *at the call*, and the caller's round end drops nothing more: a
/// second drop would double every digit. `acc = 1 + 2 + 3 = 6`; digits `123`.
#[test]
fn test_arena_object_given_to_an_own_callee_drops_once_at_the_call() {
    assert_guarded_drop_count(
        "am_obj_own_callee",
        123,
        r#"
fn eat(own t : Tag) : i32 { return t.v; }

fn scenario(mut log : Shared<Log>) : void {
    var acc : i32 = 0;
    for (i of 1..4) {
        let t : Tag = new Tag(i, log);
        acc = acc + eat(own t);
    }
    expect_eq(mut log, acc, 6);
}
"#,
    );
}

/// An object returned by a callee belongs to the caller's scope, not to the
/// callee's frame: it is alive, with its value, when the callee's frame is gone,
/// and it is dropped at the end of the caller's round. `acc = 1 + 2 + 3 = 6`;
/// digits `123`.
#[test]
fn test_arena_object_returned_by_a_callee_drops_in_the_callers_round() {
    assert_guarded_drop_count(
        "am_obj_returned",
        123,
        r#"
fn make(v : i32, log : Shared<Log>) : Tag { return new Tag(v, log); }

fn scenario(mut log : Shared<Log>) : void {
    var acc : i32 = 0;
    for (i of 1..4) {
        let t : Tag = make(i, log);
        acc = acc + t.v;
    }
    expect_eq(mut log, acc, 6);
}
"#,
    );
}

/// An object moved into a container lives as long as the container: four
/// `Shared<Node>` handles added in four rounds are all alive at the check (the
/// log still reads `0` there) and are dropped when the list goes, once each: `4`.
/// A list of owned objects is refused at its bound, so the container holds
/// handles.
#[test]
fn test_arena_object_moved_into_a_container_drops_with_the_container() {
    assert_guarded_drop_count(
        "am_obj_container",
        4,
        r#"
use std::collections::ArrayList;

fn scenario(mut log : Shared<Log>) : void {
    let l : ArrayList<Shared<Node>> = new ArrayList<Shared<Node>>();
    for (i of 0..4) {
        let n : Shared<Node> = share new Node(i, log);
        l.add(n);
    }
    if (log.n != 0) { log.n = log.n + 1000000; }
    if (l.size() != 4) { log.n = log.n + 1000000; }
}
"#,
    );
}
