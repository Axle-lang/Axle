//! What a store into a field does to the value it displaces: the stored value
//! is computed against the old one, and the old one is released after the store.
//!
//! Every program counts its destructors through the shared log of
//! `drop_support` and is held to as many releases as allocations. `Tag` appends
//! its digit to the log, so the order of the releases and of the `9` a callee
//! writes reads out of the number: a release made ahead of the value moves a
//! digit, and one made twice adds one.

use axle_codegen::OptLevel;

use super::alloc_stats::tally_at;
use super::drop_support::assert_drop_count;

/// A callee that runs while the old value is still the field's.
///
/// `replacement` writes a `9` and returns the new tag. The old tag is released
/// after the store, so the log reads 9, then 1 for the old tag, then 2 for the
/// holder's own teardown of the new one: 912. A release ahead of the value
/// reads 192.
#[test]
fn test_field_reclaim_value_computed_before_the_displaced_value_is_released() {
    const EXPECTED_LOG: i32 = 912;
    const SCENARIO: &str = r#"
class Holder {
    pub cur : Tag;
    log : Shared<Log>;
    Holder(log : Shared<Log>) { self.log = log; self.cur = new Tag(1, log); }
    fn replacement(mut self) : Tag {
        self.log.n = self.log.n * 10 + 9;
        return new Tag(2, self.log);
    }
    pub fn swap(mut self) : void { self.cur = self.replacement(); }
}

fn scenario(log : Shared<Log>) : void {
    var h : Holder = new Holder(log);
    h.swap();
}
"#;
    assert_drop_count("field_reclaim_order", EXPECTED_LOG, SCENARIO);
}

/// A value that raises leaves the field holding what it held.
///
/// The first `swap` raises before the store: nothing is released and the field
/// keeps tag 1. The second replaces it, releasing tag 1 (log 1), and the
/// holder's teardown releases tag 2: 12. A release ahead of the value frees tag
/// 1 under a field that still names it, and the teardown frees it again.
#[test]
fn test_field_reclaim_value_that_raises_keeps_the_old_value_in_the_field() {
    const EXPECTED_LOG: i32 = 12;
    const SCENARIO: &str = r#"
class Holder {
    pub cur : Tag;
    log : Shared<Log>;
    Holder(log : Shared<Log>) { self.log = log; self.cur = new Tag(1, log); }
    fn replacement(mut self, fail : bool) : Tag ! IllegalArgumentException {
        if (fail) {
            throw IllegalArgumentException("refused");
        }
        return new Tag(2, self.log);
    }
    pub fn swap(mut self, fail : bool) : void ! IllegalArgumentException {
        self.cur = self.replacement(fail);
    }
}

fn scenario(log : Shared<Log>) : void {
    var h : Holder = new Holder(log);
    var refused : i32 = 0;
    try {
        h.swap(true);
    } catch e : IllegalArgumentException {
        refused = refused + 1;
    }
    try {
        h.swap(false);
    } catch e : IllegalArgumentException {
        refused = refused + 1;
    }
}
"#;
    assert_drop_count("field_reclaim_raises", EXPECTED_LOG, SCENARIO);
}

/// The same raising store into a `Shared<T>` field, which snapshots and
/// releases in the same order: the one mechanism holds for both kinds of field.
#[test]
fn test_field_reclaim_shared_field_value_that_raises_keeps_the_old_value() {
    const EXPECTED_LOG: i32 = 12;
    const SCENARIO: &str = r#"
class Holder {
    pub cur : Shared<Tag>;
    log : Shared<Log>;
    Holder(log : Shared<Log>) { self.log = log; self.cur = share new Tag(1, log); }
    fn replacement(mut self, fail : bool) : Shared<Tag> ! IllegalArgumentException {
        if (fail) {
            throw IllegalArgumentException("refused");
        }
        return share new Tag(2, self.log);
    }
    pub fn swap(mut self, fail : bool) : void ! IllegalArgumentException {
        self.cur = self.replacement(fail);
    }
}

fn scenario(log : Shared<Log>) : void {
    var h : Holder = new Holder(log);
    var refused : i32 = 0;
    try {
        h.swap(true);
    } catch e : IllegalArgumentException {
        refused = refused + 1;
    }
    try {
        h.swap(false);
    } catch e : IllegalArgumentException {
        refused = refused + 1;
    }
}
"#;
    assert_drop_count("field_reclaim_shared_raises", EXPECTED_LOG, SCENARIO);
}

/// A nullable owner field replaced from a loop releases each displaced value.
///
/// The store widens the call's result to `Tag | null`, which the proof that the
/// field holds a unique owner has to see through. Tags 1, 2 and 3 are stored in
/// turn: 2 displaces 1 (log 1), 3 displaces 2 (log 12), and the holder's end
/// releases 3: 123.
#[test]
fn test_field_reclaim_nullable_owner_field_replaced_in_a_loop() {
    const EXPECTED_LOG: i32 = 123;
    const SCENARIO: &str = r#"
class Maybe {
    pub cur : Tag | null = null;
    Maybe() {}
}

@inline(never)
fn make(v : i32, log : Shared<Log>) : Tag {
    let t : Tag = new Tag(v, log);
    return t;
}

fn scenario(log : Shared<Log>) : void {
    var m : Maybe = new Maybe();
    for (i of 0..3) {
        m.cur = make(i + 1, log);
    }
}
"#;
    assert_drop_count("field_reclaim_nullable_loop", EXPECTED_LOG, SCENARIO);
}

/// A nullable owner field replaced by a callee that reads it, then cleared.
///
/// `swap` writes a `9`, then releases tag 1 (log 91); `clear` releases tag 2
/// (log 912) and leaves nothing for the holder's teardown.
#[test]
fn test_field_reclaim_nullable_owner_field_replaced_then_cleared() {
    const EXPECTED_LOG: i32 = 912;
    const SCENARIO: &str = r#"
class Holder {
    pub cur : Tag | null = null;
    log : Shared<Log>;
    Holder(log : Shared<Log>) { self.log = log; self.cur = new Tag(1, log); }
    fn replacement(mut self) : Tag {
        self.log.n = self.log.n * 10 + 9;
        return new Tag(2, self.log);
    }
    pub fn swap(mut self) : void { self.cur = self.replacement(); }
    pub fn clear(mut self) : void { self.cur = null; }
}

fn scenario(log : Shared<Log>) : void {
    var h : Holder = new Holder(log);
    h.swap();
    h.clear();
}
"#;
    assert_drop_count("field_reclaim_nullable_swap_clear", EXPECTED_LOG, SCENARIO);
}

/// A field handed out through a function returning its argument.
///
/// Replacing the field leaves the array to whoever received it, as when the
/// field is returned directly. No name owes its release then, so the program is
/// held to the values it reads and to releasing nothing twice.
#[test]
fn test_field_reclaim_field_returned_through_a_call_outlives_the_store() {
    const PROGRAM: &str = r#"
fn same(a : i32[]) : i32[] {
    return a;
}

fn again(a : i32[]) : i32[] {
    return same(a);
}

class Buffer {
    data : i32[];

    Buffer(first : i32) {
        self.data = new i32[64];
        self.data[0] = first;
    }

    pub fn throughOne(self) : i32[] {
        return same(self.data);
    }

    pub fn throughTwo(self) : i32[] {
        return again(self.data);
    }

    pub fn onOneBranch(self, wanted : bool) : i32[] {
        return wanted ? same(self.data) : new i32[1];
    }

    pub fn throughALocal(self) : i32[] {
        let view = same(self.data);
        return view;
    }

    pub fn replace(mut self) : void {
        self.data = new i32[64];
    }
}

fn marked() : i32[] {
    var block = new i32[64];
    block[0] = 99;
    return block;
}

/// Take back the block a wrong release would have returned, and write over it.
fn overwrite() : i32 {
    var sum : i32 = 0;
    for (k of 0..8) {
        let block = marked();
        sum = sum + block[0];
    }
    return sum;
}

fn main() : i32 {
    for (shape of 0..4) {
        var buffer = new Buffer(7);
        let held = match (shape) {
            0 => buffer.throughOne(),
            1 => buffer.throughTwo(),
            2 => buffer.onOneBranch(true),
            _ => buffer.throughALocal(),
        };
        buffer.replace();
        if (overwrite() != 792) { return 9; }
        if (held[0] != 7) { return shape as i32 + 1; }
    }
    return 0;
}
"#;
    let tag = "field_returned_through_a_call";
    let (allocs, frees) = tally_at(PROGRAM, tag, OptLevel::O0);
    assert!(
        frees <= allocs,
        "{tag}: {allocs} allocations against {frees} releases"
    );
}

/// A subclass stores another object's element in an array it inherits.
///
/// Both arrays then name one element. The store is made through the subclass and
/// the array is torn down by the base: were the field known under two names, the
/// teardown would miss the store and free that element from both arrays.
#[test]
fn test_field_reclaim_inherited_array_filled_by_a_subclass_frees_no_element_twice() {
    const PROGRAM: &str = r#"
class Item { pub n : i32; Item(n : i32) { self.n = n; } }

class Shelf {
    pub items : Item[];
    Shelf() {
        self.items = new Item[2];
        self.items[0] = new Item(1);
        self.items[1] = new Item(2);
    }
}

class SharedShelf extends Shelf {
    SharedShelf() { super(); }
    pub fn borrowFrom(mut self, other : Shelf) : void { self.items[0] = other.items[1]; }
}

fn main() : i32 {
    let first = new Shelf();
    var second = new SharedShelf();
    second.borrowFrom(first);
    return second.items[0].n + first.items[1].n - 4;
}
"#;
    let tag = "field_inherited_array_shares_an_element";
    let (allocs, frees) = tally_at(PROGRAM, tag, OptLevel::O0);
    assert!(
        frees <= allocs,
        "{tag}: {allocs} allocations against {frees} releases"
    );
}
