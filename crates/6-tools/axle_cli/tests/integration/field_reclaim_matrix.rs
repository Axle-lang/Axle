//! What a store into a field does to the value it displaces: the stored value
//! is computed against the old one, and the old one is released after the store.
//!
//! Every program counts its destructors through the shared log of
//! `drop_support` and is held to as many releases as allocations. `Tag` appends
//! its digit to the log, so the order of the releases and of the `9` a callee
//! writes reads out of the number: a release made ahead of the value moves a
//! digit, and one made twice adds one.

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
    constructor(log : Shared<Log>) { self.log = log; self.cur = new Tag(1, log); }
    fn replacement(mut self) : Tag {
        self.log.n = self.log.n * 10 + 9;
        return new Tag(2, self.log);
    }
    pub fn swap(mut self) : void { self.cur = self.replacement(); }
}

fn scenario(log : Shared<Log>) : void {
    let mut h : Holder = new Holder(log);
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
    constructor(log : Shared<Log>) { self.log = log; self.cur = new Tag(1, log); }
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
    let mut h : Holder = new Holder(log);
    let mut refused : i32 = 0;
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
    constructor(log : Shared<Log>) { self.log = log; self.cur = share new Tag(1, log); }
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
    let mut h : Holder = new Holder(log);
    let mut refused : i32 = 0;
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
    constructor() {}
}

@inline(never)
fn make(v : i32, log : Shared<Log>) : Tag {
    let t : Tag = new Tag(v, log);
    return t;
}

fn scenario(log : Shared<Log>) : void {
    let mut m : Maybe = new Maybe();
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
    constructor(log : Shared<Log>) { self.log = log; self.cur = new Tag(1, log); }
    fn replacement(mut self) : Tag {
        self.log.n = self.log.n * 10 + 9;
        return new Tag(2, self.log);
    }
    pub fn swap(mut self) : void { self.cur = self.replacement(); }
    pub fn clear(mut self) : void { self.cur = null; }
}

fn scenario(log : Shared<Log>) : void {
    let mut h : Holder = new Holder(log);
    h.swap();
    h.clear();
}
"#;
    assert_drop_count("field_reclaim_nullable_swap_clear", EXPECTED_LOG, SCENARIO);
}
