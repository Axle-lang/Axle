//! A buffer a struct literal or a local alias carries out of a field, against
//! the store that replaces that field.
//!
//! A view that survives the store keeps the displaced buffer alive, so the
//! store must not release it. A view created after the store, or a literal that
//! carries another object, does not keep it.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests;

const RING: &str = "struct Carrier { pub data : i64[]; pub n : i64; }
class Ring {
    pub(file) cells : i64[];
    Ring(n : i64) { self.cells = new i64[n]; }
    pub fn resize(mut self, n : i64) : void { self.cells = new i64[n]; }
}
";

const MAIN: &str = "fn main() : i32 { return 0; }\n";

/// How many buffer releases (`FreeArray`) `Ring.resize` holds, in a program made
/// of the ring, `user` and `MAIN`.
fn resize_releases_with(user: &str) -> usize {
    let program: HirProgram = tests::analyze_code_uninlined(&format!("{RING}{user}{MAIN}"));
    tests::count_stmts(&program, "Ring.resize", |kind| {
        matches!(kind, HirStmtKind::FreeArray { .. })
    })
}

/// A literal that carries the field's buffer past the store keeps it.
#[test]
fn test_carried_view_literal_kept_across_a_store_suppresses_the_release() {
    let user = "fn carry(mut r : Ring) : i64 {
    let p = Carrier { data: r.cells, n: 1 };
    r.resize(3);
    return p.data[0];
}";
    let fresh = "fn carry(mut r : Ring) : i64 {
    let p = Carrier { data: new i64[2], n: 1 };
    r.resize(3);
    return p.n;
}";
    assert_eq!(resize_releases_with(user), 0);
    assert_eq!(resize_releases_with(fresh), 1);
}

/// A literal that carries a fresh buffer shares nothing with the field, so the
/// store still releases the displaced buffer.
#[test]
fn test_carried_fresh_literal_across_a_store_keeps_the_release() {
    let user = "fn carry(mut r : Ring) : i64 {
    let p = Carrier { data: new i64[2], n: 1 };
    r.resize(3);
    return p.n;
}";
    assert_eq!(resize_releases_with(user), 1);
}

/// A literal returned from the function carries the buffer to the caller.
#[test]
fn test_carried_view_literal_returned_without_a_store_across_it_keeps_the_release() {
    let user = "fn out(r : Ring) : Carrier {
    return Carrier { data: r.cells, n: 2 };
}";
    assert_eq!(resize_releases_with(user), 1);
}

/// A second local name of the view, read after the store, keeps the buffer.
#[test]
fn test_local_alias_of_the_view_read_after_the_store_suppresses_the_release() {
    let user = "fn stale(mut r : Ring) : i64 {
    let c : i64[] = r.cells;
    let d : i64[] = c;
    r.resize(2);
    return d[0];
}";
    let dropped_before_store = "fn stale(mut r : Ring) : i64 {
    let c : i64[] = r.cells;
    c[0] = 1;
    r.resize(2);
    return 0;
}";
    assert_eq!(resize_releases_with(user), 0);
    assert_eq!(resize_releases_with(dropped_before_store), 1);
}

/// A view created after the store names the new buffer, not the displaced one.
#[test]
fn test_view_created_after_the_store_keeps_the_release() {
    let user = "fn early(mut r : Ring) : i64 {
    r.resize(1);
    let c : i64[] = r.cells;
    return c[0];
}";
    assert_eq!(resize_releases_with(user), 1);
}

/// A view read by index and never followed by a store leaves the displaced
/// buffer for the store to release.
#[test]
fn test_view_read_by_index_without_a_later_store_keeps_the_release() {
    let user = "fn measure(r : Ring) : i64 {
    let c : i64[] = r.cells;
    return c[0];
}";
    assert_eq!(resize_releases_with(user), 1);
}
