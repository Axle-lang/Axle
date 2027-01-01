//! A buffer held by a field, replaced by a store in a method, read off real
//! front-end output.
//!
//! The store releases the buffer it displaces, once per store, unless a view of
//! that buffer is read past the store. Each release is counted in the method
//! that makes the store, so a miscount names the store that broke.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests;

const RING: &str = "class Ring {
    pub(file) cells : i64[];
    pub(file) size : i64;
    Ring(n : i64) { self.cells = new i64[n]; self.size = n; }
    pub fn resize(mut self, n : i64) : void { self.cells = new i64[n]; }
    pub fn resizeTwice(mut self, n : i64) : void {
        self.cells = new i64[n];
        self.cells = new i64[n + 1];
    }
    pub fn resizeWhile(mut self, n : i64) : void {
        var i : i64 = 0;
        while (i < n) {
            self.cells = new i64[n];
            i = i + 1;
        }
    }
    pub fn resizeIf(mut self, n : i64, c : bool) : void {
        if (c) { self.cells = new i64[n]; }
    }
    pub fn setSize(mut self, n : i64) : void { self.size = n; }
    pub fn peek(self) : i64 { return self.cells[0]; }
    pub fn view(self) : i64[] { return self.cells; }
}
";

const MAIN: &str = "fn main() : i32 { return 0; }\n";

/// How many buffer releases (`FreeArray`) the named method holds, in a program
/// made of the ring and `user`.
fn buffer_releases_in(method: &str, user: &str) -> usize {
    let program: HirProgram = tests::analyze_code_uninlined(&format!("{RING}{user}{MAIN}"));
    tests::count_stmts(&program, method, |kind| {
        matches!(kind, HirStmtKind::FreeArray { .. })
    })
}

#[test]
fn test_buffer_field_replaced_once_releases_the_displaced_buffer_once() {
    assert_eq!(buffer_releases_in("Ring.resize", ""), 1);
}

/// Two stores displace two buffers: the constructor's is the first, the one
/// the first store made is the second.
#[test]
fn test_buffer_field_replaced_twice_releases_each_displaced_buffer() {
    assert_eq!(buffer_releases_in("Ring.resizeTwice", ""), 2);
}

#[test]
fn test_buffer_field_replaced_inside_a_loop_releases_on_each_turn() {
    assert_eq!(buffer_releases_in("Ring.resizeWhile", ""), 1);
}

#[test]
fn test_buffer_field_replaced_under_a_branch_releases_when_taken() {
    assert_eq!(buffer_releases_in("Ring.resizeIf", ""), 1);
}

/// A scalar field's store displaces no buffer.
#[test]
fn test_buffer_field_scalar_store_in_the_same_class_releases_nothing() {
    assert_eq!(buffer_releases_in("Ring.setSize", ""), 0);
    assert_eq!(buffer_releases_in("Ring.resize", ""), 1);
}

#[test]
fn test_buffer_field_read_without_a_store_releases_nothing() {
    assert_eq!(buffer_releases_in("Ring.peek", ""), 0);
    assert_eq!(buffer_releases_in("Ring.resize", ""), 1);
}

/// A view read before the store and used after it names the buffer the store
/// displaces, so the store must leave that buffer alone.
#[test]
fn test_buffer_field_view_read_after_the_store_suppresses_the_release() {
    let user = "fn stale(mut r : Ring) : i64 {
    let c : i64[] = r.cells;
    r.resize(4);
    return c[0];
}";
    let read_only = "fn read(r : Ring) : i64 {
    let v = r.view();
    return v[0];
}";
    assert_eq!(buffer_releases_in("Ring.resize", user), 0);
    assert_eq!(buffer_releases_in("Ring.resize", read_only), 1);
}

/// A view the caller keeps across a store of the same field: the caller's view
/// is the displaced buffer.
#[test]
fn test_buffer_field_accessor_view_kept_across_a_store_suppresses_the_release() {
    let user = "fn held(mut r : Ring) : i64 {
    let v = r.view();
    r.resize(3);
    return v[0];
}";
    let read_only = "fn read(r : Ring) : i64 {
    let v = r.view();
    return v[0];
}";
    assert_eq!(buffer_releases_in("Ring.resize", user), 0);
    assert_eq!(buffer_releases_in("Ring.resize", read_only), 1);
}

/// A caller that keeps the accessor's view and never stores into the field
/// leaves the displaced buffer alone, so the store's release is still there.
#[test]
fn test_buffer_field_accessor_view_not_crossing_a_store_keeps_the_release() {
    let user = "fn read(r : Ring) : i64 {
    let v = r.view();
    return v[0];
}";
    assert_eq!(buffer_releases_in("Ring.resize", user), 1);
}
