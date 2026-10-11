//! End-to-end test of Stage-2 consumption — a class invariant (`buf.length ==
//! cap`, `mask == cap - 1`) elides a masked field-rooted index
//! `self.buf[x & self.mask]`, the HashMap read-path win. Driven through the real
//! front-end (`analyze_code`), so it proves the whole chain (invariant
//! inference + verification + entry-seed + nonneg injection + masked-index
//! closure) agrees with actual sema output, not a hand-built model.
//!
//! The positive method guards the probe with `while (probed < self.cap)`, so
//! `cap >= 1` (hence `mask == cap - 1 >= 0`) is provable and the masked access
//! elides. The negative method probes under `while (true)` with no capacity
//! bound, so `mask >= 0` cannot be proven and the identical access keeps its
//! check — the soundness boundary (`x & mask` is only bounded when `mask >= 0`).

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{BoundsCheckPolicy, HirExpr, HirExprKind, HirProgram};

use super::analyze_code;

/// The number of `Elided` index accesses in the first user function whose name
/// contains `needle`.
fn elided_in(program: &HirProgram, needle: &str) -> usize {
    struct Count(usize);
    impl HirVisit for Count {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Index(i) = &e.kind {
                if matches!(i.check, BoundsCheckPolicy::Elided) {
                    self.0 += 1;
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let f = program
        .iter_user_functions()
        .find(|f| f.name.contains(needle))
        .unwrap_or_else(|| panic!("no user function named like `{needle}`"));
    let mut c = Count(0);
    for stmt in &f.body.stmts {
        walk_hir_stmt(&mut c, stmt);
    }
    if let Some(result) = &f.body.result {
        c.visit_expr(result);
    }
    c.0
}

/// A `mask == cap - 1`, `buf.length == cap` container: `guardedProbe` bounds its
/// probe by `self.cap`, `unguardedProbe` does not.
const RING: &str = r#"
class Ring {
    buf : i64[];
    cap : i64;
    mask : i64;
    constructor() {
        self.cap = 16;
        self.mask = 15;
        self.buf = malloc<i64>(16);
    }
    pub fn regrow(mut self, newCap : i64) : void {
        self.cap = newCap;
        self.mask = newCap - 1;
        self.buf = malloc<i64>(newCap);
    }
    pub fn guardedProbe(self, h : i64) : i64 {
        let mut probed : i64 = 0;
        let mut pos : i64 = h & self.mask;
        while (probed < self.cap) {
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h) { return slot; }
            pos = pos + 1;
            probed = probed + 1;
        }
        return 0 - 1;
    }
    pub fn unguardedProbe(self, h : i64) : i64 {
        let mut pos : i64 = h & self.mask;
        while (true) {
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h) { return slot; }
            pos = pos + 1;
        }
        return 0 - 1;
    }
}
fn main() : i32 {
    let r : Ring = new Ring();
    r.regrow(32);
    return (r.guardedProbe(3) + r.unguardedProbe(3)) as i32;
}
"#;

#[test]
fn test_masked_field_index_elides_under_a_capacity_guard() {
    let program = analyze_code(RING).expect("the Ring container compiles");
    assert_eq!(
        elided_in(&program, "guardedProbe"),
        1,
        "`self.buf[pos & self.mask]` must elide: `probed < cap` proves `cap >= 1`, \
         the invariant `mask == cap - 1` then `mask >= 0`, so `0 <= slot <= mask < buf.length`"
    );
}

#[test]
fn test_masked_field_index_keeps_check_without_a_capacity_guard() {
    let program = analyze_code(RING).expect("the Ring container compiles");
    assert_eq!(
        elided_in(&program, "unguardedProbe"),
        0,
        "under `while (true)` there is no `probed < cap` guard, so `cap >= 1` — hence \
         `mask >= 0` — is unprovable and the masked access must keep its bounds check"
    );
}

/// Interprocedural `cap >= 1` (the container **write-path** tier). Both classes
/// probe under `while (true)` — no local capacity guard — so the masked read
/// `self.buf[pos & self.mask]` elides *only* if `cap >= 1` is a verified class
/// invariant. `WriteGood`'s private `__regrow` is called with `self.cap * 2`, so
/// the `>= 1` precondition discharges and `cap >= 1` is proven; `WriteBad`'s
/// `__regrow` is called with an unconstrained parameter, so it cannot be — the
/// soundness boundary of the argument-precondition discharge.
const WRITE_GOOD: &str = r#"
class WriteGood {
    buf : i64[];
    cap : i64;
    mask : i64;
    constructor() {
        self.cap = 16;
        self.mask = 15;
        self.buf = malloc<i64>(16);
    }
    fn __regrow(mut self, newCap : i64) : void {
        self.cap = newCap;
        self.mask = newCap - 1;
        self.buf = malloc<i64>(newCap);
    }
    pub fn insert(mut self, h : i64) : i64 {
        if (self.cap < 4) { self.__regrow(self.cap * 2); }
        let mut pos : i64 = h & self.mask;
        while (true) {
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h) { return slot; }
            pos = pos + 1;
        }
        return 0 - 1;
    }
}
fn main() : i32 {
    let w : WriteGood = new WriteGood();
    return w.insert(3) as i32;
}
"#;

const WRITE_BAD: &str = r#"
class WriteBad {
    buf : i64[];
    cap : i64;
    mask : i64;
    constructor() {
        self.cap = 16;
        self.mask = 15;
        self.buf = malloc<i64>(16);
    }
    fn __regrow(mut self, newCap : i64) : void {
        self.cap = newCap;
        self.mask = newCap - 1;
        self.buf = malloc<i64>(newCap);
    }
    pub fn resize(mut self, capacity : i64) : void {
        self.__regrow(capacity);
    }
    pub fn insert(mut self, h : i64) : i64 {
        let mut pos : i64 = h & self.mask;
        while (true) {
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h) { return slot; }
            pos = pos + 1;
        }
        return 0 - 1;
    }
}
fn main() : i32 {
    let w : WriteBad = new WriteBad();
    w.resize(64);
    return w.insert(3) as i32;
}
"#;

#[test]
fn test_write_path_masked_index_elides_via_interprocedural_cap_positivity() {
    let program = analyze_code(WRITE_GOOD).expect("WriteGood compiles");
    assert_eq!(
        elided_in(&program, "insert"),
        1,
        "`self.buf[pos & self.mask]` under `while (true)` must elide: `__regrow` is only \
         called with `cap * 2`, so `cap >= 1` discharges interprocedurally, giving `mask >= 0`"
    );
}

#[test]
fn test_write_path_keeps_check_when_grow_argument_is_unconstrained() {
    let program = analyze_code(WRITE_BAD).expect("WriteBad compiles");
    assert_eq!(
        elided_in(&program, "insert"),
        0,
        "with `__regrow(capacity)` called on an unconstrained parameter, `cap >= 1` cannot be \
         discharged, so `mask >= 0` is unprovable and the masked access must keep its check"
    );
}
