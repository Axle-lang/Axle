//! The relational engine against every name a store can reach an object by.
//!
//! A relation over an object's field (`i < b.size()`, `i < b.data.length`, a
//! class invariant) holds only until something stores into that field. The
//! store may be spelled through the guarded name, a local alias, a field path,
//! a pointer, another argument of a call, or another instance inside a method
//! of the class: each case below takes one of those routes between the guard
//! and the access it would discharge.
//!
//! Every case is built at `O0`, where no HIR pass runs and the bounds check is
//! the language's own answer, then at `O1` and `O3`, where the relational
//! engine decides which checks fall. The three runs must agree with the
//! expected outcome: a relation kept across a store that changed its field
//! shows as a stale value, or as an out-of-bounds read the `O0` build traps.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};

/// A container whose size field and buffer are writable from outside, with a
/// length accessor the engine recognises and a getter whose guard it splices
/// into the caller; a holder that owns one; and a ring whose masked probe the
/// class invariant `mask == cap - 1`, `buf.length == cap` discharges.
const PRELUDE: &str = r#"class Bag {
    pub data : i64[];
    pub len : i64;
    constructor(n : i64) {
        self.data = new i64[n];
        self.len = n;
        for (k of 0..n) { self.data[k] = 100 + k; }
    }
    pub fn size(self) : i64 { return self.len; }
    pub fn get(self, index : i64) : i64 | null {
        if (index < 0 || index >= self.len) { return null; }
        unsafe { return getUnchecked(self.data, index); }
    }
    pub fn emptyOther(mut self, mut other : Bag) : void {
        other.len = 0;
    }
    pub fn emptyThroughAlias(mut self) : void {
        let mut o : Bag = self;
        o.len = 0;
    }
    pub fn dropFour(mut self) : void {
        self.len -= 4;
    }
    pub fn dropFourByDecrements(mut self) : void {
        self.len--;
        self.len--;
        self.len--;
        self.len--;
    }
}

class Holder {
    pub bag : Bag;
    constructor(own b : Bag) { self.bag = b; }
}

class Ring {
    buf : i64[];
    cap : i64;
    mask : i64;
    constructor() {
        self.cap = 16;
        self.mask = 15;
        self.buf = new i64[16];
    }
    pub fn regrow(mut self, newCap : i64) : void {
        self.cap = newCap;
        self.mask = newCap - 1;
        self.buf = new i64[newCap];
    }
    pub fn shrinkOther(self, mut h : RingHolder) : void {
        h.ring.buf = new i64[1];
    }
    pub fn probe(self, h : i64) : i64 {
        let mut probed : i64 = 0;
        let mut pos : i64 = h & self.mask;
        while (probed < self.cap) {
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h) { return slot; }
            pos = pos + 1;
            probed = probed + 1;
        }
        return -1;
    }
}

class RingHolder {
    pub ring : Ring;
    constructor(own r : Ring) { self.ring = r; }
}
"#;

/// What the language says a case does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The program exits with this code.
    Exits(i32),
    /// The program stops on an out-of-bounds index.
    TrapsOutOfBounds,
}

/// The exit code a stopped program reports, and the phrase it prints.
const TRAP_EXIT: i32 = 1;
const TRAP_MESSAGE: &str = "out of bounds";

/// The levels a case is held to: the floor, the default, and the top.
const LEVELS: [OptLevel; 3] = [OptLevel::O0, OptLevel::O1, OptLevel::O3];

/// Build `scenario` under the prelude at each level and require `expect`.
fn assert_outcome(tag: &str, expect: Outcome, scenario: &str) {
    let source = format!("{PRELUDE}\n{scenario}");
    for level in LEVELS {
        let (code, stderr) = build_source_and_run_at(&source, AllocCounter::Uncounted, tag, level);
        let seen = match code {
            Some(TRAP_EXIT) if stderr.contains(TRAP_MESSAGE) => Outcome::TrapsOutOfBounds,
            Some(other) => Outcome::Exits(other),
            None => panic!("{tag} at {level:?}: the program died without an exit code\n{stderr}"),
        };
        assert_eq!(seen, expect, "{tag} at {level:?}\n{stderr}");
    }
}

/// The value `get` falls back to once the size says the slot is gone.
const EMPTIED: i32 = 7;

#[test]
fn test_relational_size_store_through_the_guarded_name_drops_the_size_relation() {
    assert_outcome(
        "rel_alias_name",
        Outcome::Exits(EMPTIED),
        "@inline(never)
fn probe(mut b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    if (i >= 0 && i < b.size()) {
        b.len = 0;
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let mut b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}

#[test]
fn test_relational_size_compound_store_through_the_guarded_name_drops_the_size_relation() {
    assert_outcome(
        "rel_alias_compound",
        Outcome::Exits(EMPTIED),
        "@inline(never)
fn probe(mut b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    if (i >= 0 && i < b.size()) {
        b.len -= 4;
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let mut b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}

#[test]
fn test_relational_size_store_through_a_local_alias_drops_the_size_relation() {
    assert_outcome(
        "rel_alias_local",
        Outcome::Exits(EMPTIED),
        "@inline(never)
fn probe(mut b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    let mut q : Bag = b;
    if (i >= 0 && i < b.size()) {
        q.len = 0;
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let mut b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}

#[test]
fn test_relational_size_store_through_a_field_path_drops_the_size_relation() {
    assert_outcome(
        "rel_alias_path",
        Outcome::Exits(EMPTIED),
        "@inline(never)
fn probe(mut h : Holder, i : i64) : i64 {
    let mut got : i64 = 0;
    let b : Bag = h.bag;
    if (i >= 0 && i < b.size()) {
        h.bag.len = 0;
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let mut h : Holder = new Holder(new Bag(4)); return probe(h, 2) as i32; }
",
    );
}

#[test]
fn test_relational_size_store_through_a_pointer_drops_the_size_relation() {
    assert_outcome(
        "rel_alias_pointer",
        Outcome::Exits(EMPTIED),
        "@inline(never)
fn probe(mut b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    let mut p = &b.len;
    if (i >= 0 && i < b.size()) {
        *p = 0;
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let mut b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}

#[test]
fn test_relational_buffer_store_through_a_local_alias_keeps_the_bounds_check() {
    assert_outcome(
        "rel_alias_buffer",
        Outcome::TrapsOutOfBounds,
        "@inline(never)
fn probe(mut b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    let mut q : Bag = b;
    if (i >= 0 && i < b.data.length) {
        q.data = new i64[0];
        got = b.data[i];
    }
    return got;
}
fn main() : i32 { let mut b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}

#[test]
fn test_relational_callee_emptying_another_argument_drops_the_size_relation() {
    assert_outcome(
        "rel_alias_callee_arg",
        Outcome::Exits(EMPTIED),
        "@inline(never)
fn probe(mut b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    let mut q : Bag = b;
    if (i >= 0 && i < b.size()) {
        b.emptyOther(q);
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let mut b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}

#[test]
fn test_relational_callee_emptying_through_an_alias_of_self_drops_the_size_relation() {
    assert_outcome(
        "rel_alias_callee_self",
        Outcome::Exits(EMPTIED),
        "@inline(never)
fn probe(mut b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    if (i >= 0 && i < b.size()) {
        b.emptyThroughAlias();
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let mut b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}

#[test]
fn test_relational_callee_shrinking_by_compound_store_drops_the_size_relation() {
    assert_outcome(
        "rel_alias_callee_compound",
        Outcome::Exits(EMPTIED),
        "@inline(never)
fn probe(mut b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    if (i >= 0 && i < b.size()) {
        b.dropFour();
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let mut b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}

#[test]
fn test_relational_callee_shrinking_by_decrements_drops_the_size_relation() {
    assert_outcome(
        "rel_alias_callee_decrement",
        Outcome::Exits(EMPTIED),
        "@inline(never)
fn probe(mut b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    if (i >= 0 && i < b.size()) {
        b.dropFourByDecrements();
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let mut b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}

#[test]
fn test_relational_invariant_broken_in_another_instance_keeps_the_masked_check() {
    assert_outcome(
        "rel_alias_invariant_path",
        Outcome::TrapsOutOfBounds,
        "fn main() : i32 {
    let r : Ring = new Ring();
    r.regrow(32);
    let mut h : RingHolder = new RingHolder(new Ring());
    r.shrinkOther(h);
    return h.ring.probe(5) as i32;
}
",
    );
}

/// The control: with nothing stored between the guard and the read, every
/// level reads the slot.
#[test]
fn test_relational_size_relation_with_no_store_reads_the_slot() {
    assert_outcome(
        "rel_alias_control",
        Outcome::Exits(102),
        "@inline(never)
fn probe(b : Bag, i : i64) : i64 {
    let mut got : i64 = 0;
    if (i >= 0 && i < b.size()) {
        got = b.get(i) ?? 7;
    }
    return got;
}
fn main() : i32 { let b : Bag = new Bag(4); return probe(b, 2) as i32; }
",
    );
}
