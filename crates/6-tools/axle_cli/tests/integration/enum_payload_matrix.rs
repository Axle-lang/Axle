//! What a store into an owning-enum local or field does to the payload it
//! displaces, and what the holder of an enum field releases when it dies.
//!
//! An enum is an inline value: a store overwrites the payload pointer in place,
//! so the displaced payload loses its last name at that store. Every program
//! counts the `Node` destructors through the shared log of `drop_support` and is
//! held to as many releases as allocations; a payload the store forgets reads as
//! a missing digit, and one released twice as an extra one or a crash.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};
use super::drop_support::assert_drop_count;

/// The enum every scenario stores through.
const SLOT: &str = "enum Slot { Empty, Full(Node) }
";

/// A class holding a `Slot` in a field, built over `Node(1)`. `peek` reads the
/// field through a match binder without taking anything from it.
const HOLDER: &str = "class Holder {
    pub s : Slot;
    constructor(log : Shared<Log>) { self.s = Slot::Full(new Node(1, log)); }

    pub fn peek(self) : i32 {
        match self.s {
            Slot::Full(n) => { return n.v; },
            Slot::Empty => { return 0; }
        }
    }
}
";

/// `scenario` over `Slot`, counted against `expected` releases.
fn assert_slot_drops(tag: &str, expected: i32, scenario: &str) {
    assert_drop_count(tag, expected, &format!("{SLOT}{scenario}"));
}

/// `scenario` over a `Holder` whose field is a `Slot`, counted against
/// `expected` releases.
fn assert_holder_drops(tag: &str, expected: i32, scenario: &str) {
    assert_slot_drops(tag, expected, &format!("{HOLDER}{scenario}"));
}

#[test]
fn test_enum_payload_replaced_by_another_payload_is_released() {
    assert_slot_drops(
        "enum_payload_replaced",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = Slot::Full(new Node(1, log));
    s = Slot::Full(new Node(2, log));
}
"#,
    );
}

#[test]
fn test_enum_payload_replaced_by_the_empty_variant_is_released() {
    assert_slot_drops(
        "enum_payload_to_empty",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = Slot::Full(new Node(1, log));
    s = Slot::Empty;
}
"#,
    );
}

#[test]
fn test_enum_payload_replaced_on_every_loop_iteration_is_released() {
    assert_slot_drops(
        "enum_payload_in_a_loop",
        4,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = Slot::Full(new Node(0, log));
    let mut i : i32 = 1;
    while (i <= 3) {
        s = Slot::Full(new Node(i, log));
        i = i + 1;
    }
}
"#,
    );
}

#[test]
fn test_enum_payload_survives_a_trip_through_the_empty_variant() {
    assert_slot_drops(
        "enum_payload_via_empty",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = Slot::Full(new Node(1, log));
    s = Slot::Empty;
    s = Slot::Full(new Node(2, log));
}
"#,
    );
}

#[test]
fn test_enum_payload_read_by_a_match_is_released_when_replaced() {
    assert_slot_drops(
        "enum_payload_after_match",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = Slot::Full(new Node(1, log));
    match s {
        Slot::Full(n) => { let seen : i32 = n.v; }
        Slot::Empty => { }
    }
    s = Slot::Full(new Node(2, log));
}
"#,
    );
}

#[test]
fn test_enum_payload_moved_out_by_a_match_binder_is_not_released_twice() {
    assert_slot_drops(
        "enum_payload_moved_by_binder",
        2,
        r#"
fn take(own n : Node) : void { }

fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = Slot::Full(new Node(1, log));
    match s {
        Slot::Full(n) => { take(n); }
        Slot::Empty => { }
    }
    s = Slot::Full(new Node(2, log));
}
"#,
    );
}

#[test]
fn test_enum_payload_replaced_by_a_function_result_is_released() {
    assert_slot_drops(
        "enum_payload_from_a_function",
        2,
        r#"
fn make(v : i32, log : Shared<Log>) : Slot {
    return Slot::Full(new Node(v, log));
}

fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = make(1, log);
    s = make(2, log);
}
"#,
    );
}

#[test]
fn test_enum_payload_replaced_by_another_enum_local_is_released_once() {
    assert_slot_drops(
        "enum_payload_from_a_local",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = Slot::Full(new Node(1, log));
    let t : Slot = Slot::Full(new Node(2, log));
    s = t;
}
"#,
    );
}

#[test]
fn test_enum_shared_payload_replaced_is_released() {
    assert_drop_count(
        "enum_shared_payload_replaced",
        2,
        r#"
enum Cell { Void, Held(Shared<Node>) }

fn scenario(log : Shared<Log>) : void {
    let mut s : Cell = Cell::Held(share new Node(1, log));
    s = Cell::Held(share new Node(2, log));
}
"#,
    );
}

/// A second name on the first payload means the store displaces nothing the
/// local alone holds: the program must not release the payload twice. It may
/// leak it, so only the absence of a crash is asked.
#[test]
fn test_enum_payload_with_a_second_name_is_never_released_twice() {
    const SOURCE: &str = r#"
class Log { pub n : i32 = 0; }

class Node {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}

enum Slot { Empty, Full(Node) }

fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = Slot::Full(new Node(1, log));
    let t : Slot = s;
    s = Slot::Full(new Node(2, log));
}

fn main() : i32 {
    let log : Shared<Log> = share new Log();
    scenario(log);
    return log.n;
}
"#;
    const MOST_RELEASES: i32 = 2;
    let (code, stderr) = build_source_and_run_at(
        SOURCE,
        AllocCounter::Uncounted,
        "enum_payload_second_name",
        OptLevel::O0,
    );
    let released = code.expect("the program exits");
    assert!(
        (0..=MOST_RELEASES).contains(&released),
        "{released} destructor runs for two payloads\n{stderr}"
    );
}

/// A value that raises leaves the buffer in the local, and scope exit releases
/// it once: a release made ahead of the value freed it under the local.
#[test]
fn test_array_store_whose_value_raises_releases_the_old_buffer_once() {
    assert_drop_count(
        "array_store_that_raises",
        0,
        r#"
fn mk(n : i32) : i8[] ! IllegalArgumentException {
    if (n > 5) {
        throw IllegalArgumentException("big");
    }
    return new i8[8];
}

fn scenario(log : Shared<Log>) : void {
    let mut buf : i8[] = new i8[64];
    buf[0] = 7;
    try {
        buf = mk(9);
    } catch e : IllegalArgumentException {
    }
    try {
        buf = mk(1);
    } catch e : IllegalArgumentException {
    }
}
"#,
    );
}

#[test]
fn test_enum_store_whose_value_raises_releases_the_old_payload_once() {
    assert_slot_drops(
        "enum_store_that_raises",
        1,
        r#"
fn make(n : i32, log : Shared<Log>) : Slot ! IllegalArgumentException {
    if (n > 5) {
        throw IllegalArgumentException("big");
    }
    return Slot::Full(new Node(n, log));
}

fn scenario(log : Shared<Log>) : void {
    let mut s : Slot = Slot::Full(new Node(1, log));
    try {
        s = make(9, log);
    } catch e : IllegalArgumentException {
    }
}
"#,
    );
}

#[test]
fn test_enum_field_replaced_then_holder_dropped_releases_both_payloads() {
    assert_holder_drops(
        "enum_field_replaced_then_dropped",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut h : Holder = new Holder(log);
    h.s = Slot::Full(new Node(2, log));
}
"#,
    );
}

#[test]
fn test_enum_field_torn_down_with_its_holder_releases_the_payload() {
    assert_holder_drops(
        "enum_field_teardown_only",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let h : Holder = new Holder(log);
}
"#,
    );
}

#[test]
fn test_enum_field_replaced_twice_releases_every_payload() {
    assert_holder_drops(
        "enum_field_replaced_twice",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut h : Holder = new Holder(log);
    h.s = Slot::Full(new Node(2, log));
    h.s = Slot::Full(new Node(3, log));
}
"#,
    );
}

#[test]
fn test_enum_field_replaced_by_the_empty_variant_releases_the_payload_once() {
    assert_holder_drops(
        "enum_field_to_empty",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut h : Holder = new Holder(log);
    h.s = Slot::Empty;
}
"#,
    );
}

#[test]
fn test_enum_field_read_through_a_match_binder_is_released_once() {
    assert_holder_drops(
        "enum_field_read_by_a_match",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut h : Holder = new Holder(log);
    let seen : i32 = h.peek();
    h.s = Slot::Full(new Node(2, log));
}
"#,
    );
}

/// A whole-enum copy out of the field is a second name on the payload, so the
/// holder must not release it under the copy: the field is never proved
/// single-owner and its current payload is left to leak. The store hands the
/// displaced payload to the copy, which releases it once when its scope ends, so
/// at most one destructor runs and the copy still reads a live payload.
#[test]
fn test_enum_field_copied_out_is_never_released_under_the_copy() {
    const SOURCE: &str = r#"
class Log { pub n : i32 = 0; }

class Node {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}

enum Slot { Empty, Full(Node) }

class Holder {
    pub s : Slot;
    constructor(log : Shared<Log>) { self.s = Slot::Full(new Node(1, log)); }
}

fn scenario(log : Shared<Log>) : i32 {
    let mut h : Holder = new Holder(log);
    let copy : Slot = h.s;
    h.s = Slot::Full(new Node(2, log));
    match copy {
        Slot::Full(n) => { return n.v; },
        Slot::Empty => { return 0; }
    }
}

fn main() : i32 {
    let log : Shared<Log> = share new Log();
    let seen : i32 = scenario(log);
    return log.n + seen;
}
"#;
    /// What the copy reads: the exit code adds one per released payload.
    const COPY_READS: i32 = 1;
    /// The copy releasing the payload it took from the displaced field value.
    const COPY_RELEASES_ITS_PAYLOAD: i32 = 1;
    let (code, stderr) = build_source_and_run_at(
        SOURCE,
        AllocCounter::Uncounted,
        "enum_field_copied_out",
        OptLevel::O0,
    );
    let exit = code.expect("the program exits");
    assert!(
        (COPY_READS..=COPY_READS + COPY_RELEASES_ITS_PAYLOAD).contains(&exit),
        "exit {exit}: a payload was released under a name that still reads it, or twice\n{stderr}"
    );
}
