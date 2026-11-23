//! Buffer-growth soundness matrix: a buffer replaced by a larger copy, by a
//! loop-local replacement, by a helper call and by a method that reads the old
//! buffer while building the new one.
//!
//! Growth is the shape that exposes a release ordered before the read of the old
//! contents (a use-after-free, visible as a wrong element) or one that never runs
//! (a leak per growth, visible as an unbalanced tally), so each scenario reads
//! every element it copied back.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};
use super::soundness_matrix_support::{assert_sound, Expect};

#[test]
fn test_buffer_grown_by_a_loop_local_replacement_keeps_every_element() {
    assert_sound(
        "sm_arr_grow_loop_local",
        Expect { drops: 0, value: 0 },
        r#"
fn grow(total : i32) : i32 {
    let mut buf : i8[] = new i8[64];
    for (i of 0..64) { buf[i] = 1; }
    let mut used : i32 = 64;
    while (used < total) {
        let mut bigger : i8[] = new i8[(used + 128) as i64];
        for (i of 0..used) { bigger[i] = buf[i]; }
        buf = bigger;
        used = used + 64;
    }
    let mut kept : i32 = 0;
    for (i of 0..64) { kept = kept + buf[i] as i32; }
    return kept - 64 + (buf.length as i32 - (used - 64 + 128));
}
fn scenario(log : Shared<Log>) : i32 {
    let mut bad : i32 = 0;
    for (k of 0..10) { bad = bad + grow(1000); }
    return bad;
}
"#,
    );
}

#[test]
fn test_buffer_grown_through_a_helper_call_keeps_every_element() {
    assert_sound(
        "sm_arr_grow_helper",
        Expect { drops: 0, value: 0 },
        r#"
fn growTo(old : i8[], used : i32, room : i32) : i8[] {
    let mut bigger : i8[] = new i8[room as i64];
    for (i of 0..used) { bigger[i] = old[i]; }
    return bigger;
}
fn grow(total : i32) : i32 {
    let mut buf : i8[] = new i8[64];
    for (i of 0..64) { buf[i] = 1; }
    let mut used : i32 = 64;
    while (used < total) {
        buf = growTo(buf, used, used + 128);
        used = used + 64;
    }
    let mut kept : i32 = 0;
    for (i of 0..64) { kept = kept + buf[i] as i32; }
    return kept - 64 + (buf.length as i32 - (used - 64 + 128));
}
fn scenario(log : Shared<Log>) : i32 {
    let mut bad : i32 = 0;
    for (k of 0..10) { bad = bad + grow(1000); }
    return bad;
}
"#,
    );
}

/// A view bound to a local, then the field grown while the view is live, then
/// the view read.
///
/// The field must keep leaking the displaced buffer here: releasing it frees the
/// storage the view reads, and the sum over the view then reads reclaimed bytes.
/// The tally is not asked, since the leak is the price of the view; only the
/// value read through it is.
const HELD_VIEW_ACROSS_GROWTH: &str = r#"
class ByteBuf {
    data : i8[]; pub used : i32; room : i32;
    constructor() { self.data = new i8[16]; self.used = 0; self.room = 16; }
    pub fn raw(self) : i8[] { return self.data; }
    pub fn push(mut self, b : i8) : void {
        if (self.used == self.room) { self.grow(self.room * 2); }
        self.data[self.used] = b; self.used = self.used + 1;
    }
    pub fn force(mut self) : void { self.grow(self.room * 2); }
    fn grow(mut self, n : i32) : void {
        let mut bigger : i8[] = new i8[n as i64];
        for (i of 0..self.used) { bigger[i] = self.data[i]; }
        self.data = bigger; self.room = n;
    }
}
fn scenario() : i32 {
    let mut b = new ByteBuf();
    for (i of 0..16) { b.push(1); }
    let raw : i8[] = b.raw();
    b.force();
    let mut s : i32 = 0;
    for (i of 0..16) { s = s + (raw[i] as i32); }
    return s - 16;
}
fn main() : i32 { return scenario(); }
"#;

#[test]
fn test_buffer_view_held_across_a_growth_reads_the_old_contents() {
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(
            HELD_VIEW_ACROSS_GROWTH,
            AllocCounter::Uncounted,
            "sm_arr_view_held_across_grow",
            level,
        );
        assert_eq!(
            code,
            Some(0),
            "a view held across a growth must still read the buffer it was taken of\n{stderr}"
        );
    }
}

#[test]
fn test_field_buffer_replaced_by_a_copy_that_reads_the_old_buffer() {
    assert_sound(
        "sm_arr_field_copy_bigger",
        Expect { drops: 0, value: 0 },
        r#"
class Buf {
    pub data : i32[];
    constructor() {
        self.data = new i32[4];
        for (i of 0..4) { self.data[i] = i; }
    }
    fn copyBigger(self) : i32[] {
        let mut bigger : i32[] = new i32[(self.data.length + 4) as i64];
        for (i of 0..self.data.length) { bigger[i] = self.data[i]; }
        return bigger;
    }
    pub fn grow(mut self) : void { self.data = self.copyBigger(); }
}
fn scenario(log : Shared<Log>) : i32 {
    let mut b : Buf = new Buf();
    for (k of 0..20) { b.grow(); }
    let mut s : i32 = 0;
    for (i of 0..b.data.length) { s = s + b.data[i]; }
    let mut bad : i32 = 0;
    if (s != 6) { bad = 1; }
    if (b.data.length != 84) { bad = bad + 2; }
    return bad;
}
"#,
    );
}
