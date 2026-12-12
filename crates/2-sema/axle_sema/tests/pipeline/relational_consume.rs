//! End-to-end test of Stage-2 consumption — a class invariant (`buf.length ==
//! cap`, `mask == cap - 1`) elides a masked field-rooted index
//! `self.buf[x & self.mask]`, the HashMap read-path win. Driven through the real
//! front-end (`analyze_code`), so it proves the whole chain (invariant
//! inference + verification + entry-seed + nonneg injection + masked-index
//! closure) agrees with actual sema output, not a hand-built model.
//!
//! The positive method guards the probe with `while (probed < self.cap)`, so
//! `cap >= 1` (hence `mask == cap - 1 >= 0`) is provable and the masked access
//! elides. The unbounded method probes under `while (true)` with no local
//! capacity bound; it elides too, because `main` grows the container with the
//! literal `r.regrow(32)` — sema spells that argument as the widening cast
//! `32 as i64`, and the positivity discharge peels it, so every call site passes
//! `>= 1`, `cap >= 1` is a verified class invariant, and `mask >= 0` follows.
//! The soundness boundary is the argument's spelling, not the probe's shape:
//! `WRITE_BAD` reaches its grow helper through an unconstrained parameter, so
//! the floor never discharges and the identical masked access keeps its check
//! (`x & mask` is only bounded when `mask >= 0`).

use axle_hir_core::stamp::{PassId, Stamped};
use axle_hir_core::verdict::BoundsCheckPolicy;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema::Transform;

use super::{analyze_code, analyze_code_without_transforms};

/// The number of `Elided` index accesses in the user function the needle
/// names — `needle` itself for a free function, its last segment for a method
/// (`probe.guardedProbe`).
///
/// A whole name or a whole trailing segment, never `contains`: `guardedProbe`
/// is a substring of `unguardedProbe`, so a `contains` match could land on the
/// wrong function — and pick which one by iteration order.
pub(super) fn elided_in(program: &HirProgram, needle: &str) -> usize {
    ElidedBy::AnyPass.count_in(program, needle)
}

/// [`elided_in`] restricted to the accesses `relational` elided. A loop's
/// precheck also stamps its accesses `Elided`, and traps before the loop runs:
/// a count of every elision cannot tell a relation that proved too much from a
/// guard that moved.
pub(super) fn relationally_elided_in(program: &HirProgram, needle: &str) -> usize {
    ElidedBy::Pass(PassId::Relational).count_in(program, needle)
}

/// Which elisions a count takes in.
#[derive(Debug, Clone, Copy)]
enum ElidedBy {
    AnyPass,
    Pass(PassId),
}

impl ElidedBy {
    fn admits(self, check: Stamped<BoundsCheckPolicy>) -> bool {
        let elided = matches!(check.value, BoundsCheckPolicy::Elided);
        match self {
            ElidedBy::AnyPass => elided,
            ElidedBy::Pass(pass) => elided && check.by == pass,
        }
    }

    /// The index accesses this admits in the user function `needle` names.
    fn count_in(self, program: &HirProgram, needle: &str) -> usize {
        struct Count {
            by: ElidedBy,
            found: usize,
        }
        impl HirVisit for Count {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Index(access) = &e.kind {
                    if self.by.admits(access.check) {
                        self.found += 1;
                    }
                }
                walk_hir_expr(self, e);
            }
        }

        let suffix = format!(".{needle}");
        let function = program
            .iter_user_functions()
            .find(|f| f.name == needle || f.name.ends_with(&suffix))
            .unwrap_or_else(|| panic!("no user function named `{needle}` or ending `{suffix}`"));
        let mut count = Count { by: self, found: 0 };
        for stmt in &function.body.stmts {
            walk_hir_stmt(&mut count, stmt);
        }
        if let Some(result) = &function.body.result {
            count.visit_expr(result);
        }
        count.found
    }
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
        self.buf = new i64[16];
    }
    pub fn regrow(mut self, newCap : i64) : void {
        self.cap = newCap;
        self.mask = newCap - 1;
        self.buf = new i64[newCap];
    }
    pub fn guardedProbe(self, h : i64) : i64 {
        var probed : i64 = 0;
        var pos : i64 = h & self.mask;
        while (probed < self.cap) {
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h) { return slot; }
            pos = pos + 1;
            probed = probed + 1;
        }
        return -1;
    }
    pub fn unguardedProbe(self, h : i64) : i64 {
        var pos : i64 = h & self.mask;
        while (true) {
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h) { return slot; }
            pos = pos + 1;
        }
        return -1;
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
fn test_masked_field_index_elides_under_a_literal_grow_argument() {
    let program = analyze_code(RING).expect("the Ring container compiles");
    assert_eq!(
        elided_in(&program, "unguardedProbe"),
        1,
        "under `while (true)` the masked access still elides: `main` calls \
         `r.regrow(32)`, a literal under a widening cast, so the positivity \
         discharge proves `newCap >= 1` at every call site and `cap >= 1` becomes \
         a class invariant — `mask == cap - 1` then gives `mask >= 0`, so \
         `0 <= slot <= mask < buf.length`"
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
        self.buf = new i64[16];
    }
    fn __regrow(mut self, newCap : i64) : void {
        self.cap = newCap;
        self.mask = newCap - 1;
        self.buf = new i64[newCap];
    }
    pub fn insert(mut self, h : i64) : i64 {
        if (self.cap < 4) { self.__regrow(self.cap * 2); }
        var pos : i64 = h & self.mask;
        while (true) {
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h) { return slot; }
            pos = pos + 1;
        }
        return -1;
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
        self.buf = new i64[16];
    }
    fn __regrow(mut self, newCap : i64) : void {
        self.cap = newCap;
        self.mask = newCap - 1;
        self.buf = new i64[newCap];
    }
    pub fn resize(mut self, capacity : i64) : void {
        self.__regrow(capacity);
    }
    pub fn insert(mut self, h : i64) : i64 {
        var pos : i64 = h & self.mask;
        while (true) {
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h) { return slot; }
            pos = pos + 1;
        }
        return -1;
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

/// A probe that calls a method of its own receiver inside the loop: the call
/// is handed `self`, so it is a field barrier unless the callee is summarised
/// as writing nothing. `weight` loops over locals only — a body the purity
/// classifier, which admits no loop, cannot prove — and `tally` stores a
/// scalar field.
///
/// `resize` reaches its grow helper through an unconstrained parameter, so
/// `cap >= 1` is no class invariant: only the loop's own `probed < self.cap`
/// proves it, and that relation over a field is what a barrier kills.
const CALLING_PROBE: &str = r#"
class Probe {
    buf : i64[];
    cap : i64;
    mask : i64;
    hits : i64;
    constructor() {
        self.cap = 16;
        self.mask = 15;
        self.buf = new i64[16];
        self.hits = 0;
    }
    fn __regrow(mut self, newCap : i64) : void {
        self.cap = newCap;
        self.mask = newCap - 1;
        self.buf = new i64[newCap];
    }
    pub fn resize(mut self, capacity : i64) : void {
        self.__regrow(capacity);
    }
    fn weight(self, k : i64) : i64 {
        var w : i64 = 0;
        var i : i64 = 0;
        while (i < k) {
            w = w + i;
            i = i + 1;
        }
        return w;
    }
    fn tally(mut self, k : i64) : i64 {
        self.hits = self.hits + k;
        return self.hits;
    }
    pub fn weighedProbe(self, h : i64) : i64 {
        var probed : i64 = 0;
        var pos : i64 = h & self.mask;
        while (probed < self.cap) {
            let w : i64 = self.weight(3);
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h + w) { return slot; }
            pos = pos + 1;
            probed = probed + 1;
        }
        return -1;
    }
    pub fn countedProbe(mut self, h : i64) : i64 {
        var probed : i64 = 0;
        var pos : i64 = h & self.mask;
        while (probed < self.cap) {
            let w : i64 = self.tally(1);
            let slot : i64 = pos & self.mask;
            if (self.buf[slot] == h + w) { return slot; }
            pos = pos + 1;
            probed = probed + 1;
        }
        return -1;
    }
}
fn main() : i32 {
    let p : Probe = new Probe();
    p.resize(64);
    return (p.weighedProbe(3) + p.countedProbe(3)) as i32;
}
"#;

/// The probe program with `weight` and `tally` left as calls.
fn calling_probe() -> HirProgram {
    analyze_code_without_transforms(CALLING_PROBE, &[Transform::InlineTrivial])
        .expect("the calling probe compiles")
}

#[test]
fn test_masked_field_index_elides_across_a_call_summarised_as_writing_nothing() {
    assert_eq!(
        elided_in(&calling_probe(), "weighedProbe"),
        1,
        "`self.weight(3)` is handed `self` but writes nothing in it, so the call is \
         no field barrier and `self.buf[pos & self.mask]` keeps its relations"
    );
}

#[test]
fn test_masked_field_index_keeps_its_check_across_a_call_that_stores_a_field() {
    assert_eq!(
        elided_in(&calling_probe(), "countedProbe"),
        0,
        "`self.tally(1)` stores a scalar field of `self`, so the call stays a field \
         barrier and the masked access keeps its check"
    );
}
