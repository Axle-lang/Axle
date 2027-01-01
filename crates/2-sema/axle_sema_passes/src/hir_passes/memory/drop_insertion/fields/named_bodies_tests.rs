//! What the result of a call may be a view of, by the bodies the call may run and the
//! accessors they hand on.
//!
//! `Ring.resize` replaces a buffer that `Ring.raw` returns. Each program below keeps the
//! result of one more call: the store releases the buffer it displaces unless a body that
//! call may run hands the buffer back.

use crate::tests::array_releases_in;

const RING: &str = "class Ring {
    pub(file) cells : i64[];
    Ring() { self.cells = new i64[4]; }
    pub fn resize(mut self, n : i64) : void { self.cells = new i64[n]; }
    pub fn raw(self) : i64[] { return self.cells; }
}
";

/// A trait nothing in `Ring` knows, with one method of every kind of result.
const NAMED: &str = "trait Named {
    fn name(self) : string;
    fn marks(self) : i64[];
    fn age(self) : i32;
}
class Cat : Named {
    pub fn name(self) : string { return \"cat\"; }
    pub fn marks(self) : i64[] { return new i64[2]; }
    pub fn age(self) : i32 { return 3; }
}
";

/// A trait whose two classes disagree: one hands its field out, the other a new buffer.
const SOURCES: &str = "trait Source { fn read(self) : i64[]; }
class Tank : Source {
    pub(file) water : i64[];
    Tank() { self.water = new i64[4]; }
    pub fn refill(mut self) : void { self.water = new i64[8]; }
    pub fn read(self) : i64[] { return self.water; }
}
class Spring : Source {
    pub fn read(self) : i64[] { return new i64[1]; }
}
";

/// The buffers `method` releases in a program made of `parts`.
fn releases_in(method: &str, parts: &[&str]) -> usize {
    array_releases_in(method, &parts.concat())
}

/// Every position that keeps a result past its expression.
#[test]
fn test_trait_result_kept_leaves_a_field_of_another_class_alone() {
    let keepers = [
        "fn ask(who : Named) : string { return who.name(); }\n",
        "fn ask(who : Named) : i64[] { return who.marks(); }\n",
        "fn ask(who : Named) : i64 { let m = who.marks(); return m[0]; }\n",
        "fn ask(who : Named) : i32 { return who.age(); }\n",
        "fn ask(who : Named, c : bool) : string { return c ? who.name() : \"none\"; }\n",
        "fn ask(who : Named) : i64 {
    var sum : i64 = 0;
    for (mark of who.marks()) { sum = sum + mark; }
    return sum;
}
",
    ];
    for keeper in keepers {
        assert_eq!(
            releases_in("Ring.resize", &[RING, NAMED, keeper]),
            1,
            "{keeper}"
        );
    }
}

/// The view a trait method does hand out is withheld, and no other field with it.
#[test]
fn test_trait_result_returned_withholds_only_the_field_a_method_returns() {
    let keeper = "fn drain(s : Source) : i64[] { return s.read(); }
fn stale(mut t : Tank, s : Source) : i64 {
    let w = drain(s);
    t.refill();
    return w[0];
}
";
    let program = [RING, SOURCES, keeper];
    assert_eq!(releases_in("Tank.refill", &program), 0);
    assert_eq!(releases_in("Ring.resize", &program), 1);
}

/// A view held by a local is judged by what runs while the local is read.
#[test]
fn test_trait_result_held_is_lost_only_to_a_store_under_it() {
    let read_then_refill = "fn sip(mut t : Tank, s : Source) : i64 {
    let w = s.read();
    let first = w[0];
    t.refill();
    return first;
}
";
    let refill_then_read = "fn sip(mut t : Tank, s : Source) : i64 {
    let w = s.read();
    t.refill();
    return w[0];
}
";
    assert_eq!(releases_in("Tank.refill", &[SOURCES, read_then_refill]), 1);
    assert_eq!(releases_in("Tank.refill", &[SOURCES, refill_then_read]), 0);
}

/// The body behind a function value has no name: it may hand any returned field back.
#[test]
fn test_function_value_result_kept_withholds_every_returned_field() {
    let keeper = "fn stale(mut r : Ring, read : () => i64[]) : i64 {
    let v = read();
    r.resize(3);
    return v[0];
}
";
    assert_eq!(releases_in("Ring.resize", &[RING, keeper]), 0);
    assert_eq!(releases_in("Ring.resize", &[RING]), 1);
}

/// Functions that hand on what `Ring.raw` returned: one step, two steps, and a pair that
/// call each other before one of them reads the ring.
const HANDED_ON: &str = "fn once(r : Ring) : i64[] { return r.raw(); }
fn twice(r : Ring) : i64[] { return once(r); }
fn odd(r : Ring, n : i32) : i64[] { return n == 0 ? r.raw() : even(r, n - 1); }
fn even(r : Ring, n : i32) : i64[] { return n == 0 ? twice(r) : odd(r, n - 1); }
";

const HANDED_ON_CALLS: [&str; 4] = ["r.raw()", "once(r)", "twice(r)", "odd(r, 3)"];

/// Nobody keeps what the accessors hand on: the store releases what it displaces.
#[test]
fn test_handed_on_view_read_in_place_keeps_the_release() {
    assert_eq!(releases_in("Ring.resize", &[RING, HANDED_ON]), 1);
    for call in HANDED_ON_CALLS {
        let user = format!("fn read(r : Ring) : i64 {{ return {call}[0]; }}\n");
        assert_eq!(
            releases_in("Ring.resize", &[RING, HANDED_ON, &user]),
            1,
            "{call}"
        );
    }
}

/// The caller reads the view once the buffer is replaced, however many functions handed
/// it on.
#[test]
fn test_handed_on_view_read_after_a_store_withholds_the_release() {
    for call in HANDED_ON_CALLS {
        let user = format!(
            "fn stale(mut r : Ring) : i64 {{
    let v = {call};
    r.resize(3);
    return v[0];
}}
"
        );
        assert_eq!(
            releases_in("Ring.resize", &[RING, HANDED_ON, &user]),
            0,
            "{call}"
        );
    }
}

/// A loop reads the view on every turn, and the body of the loop replaces the buffer.
#[test]
fn test_handed_on_view_walked_over_a_store_withholds_the_release() {
    for call in HANDED_ON_CALLS {
        let user = format!(
            "fn walk(mut r : Ring) : i64 {{
    var sum : i64 = 0;
    for (cell of {call}) {{ r.resize(3); sum = sum + cell; }}
    return sum;
}}
"
        );
        assert_eq!(
            releases_in("Ring.resize", &[RING, HANDED_ON, &user]),
            0,
            "{call}"
        );
    }
}

/// The view waits in the handle of a task, and may be read once the buffer is replaced.
#[test]
fn test_launched_accessor_withholds_the_field_it_returns() {
    let user = "fn later(mut r : Shared<Ring>) : i64 {
    let waiting = spawn r.raw();
    r.resize(3);
    let v = await waiting;
    return v[0];
}
";
    assert_eq!(releases_in("Ring.resize", &[RING, user]), 0);
}

/// An accessor of one field hands on nothing of another.
#[test]
fn test_handed_on_view_withholds_no_other_field() {
    let pair = "class Pair {
    pub(file) left : i64[];
    pub(file) right : i64[];
    Pair() { self.left = new i64[2]; self.right = new i64[2]; }
    pub fn setLeft(mut self) : void { self.left = new i64[3]; }
    pub fn setRight(mut self) : void { self.right = new i64[3]; }
    pub fn getLeft(self) : i64[] { return self.left; }
    pub fn first(self) : i64[] { return self.getLeft(); }
}
fn stale(mut p : Pair) : i64 {
    let v = p.first();
    p.setLeft();
    return v[0];
}
";
    assert_eq!(releases_in("Pair.setLeft", &[pair]), 0);
    assert_eq!(releases_in("Pair.setRight", &[pair]), 1);
}
