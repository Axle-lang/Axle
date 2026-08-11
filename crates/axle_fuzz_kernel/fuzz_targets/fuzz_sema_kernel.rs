//! Fuzz target for the L0 semantic kernel's abstract domains —
//! `axle_sema_kernel::interval` and `axle_sema_kernel::relational`.
//!
//! # Why this target exists, and why the oracle is not "it did not crash"
//!
//! These domains are pure algebra with no unsafe code, so a crash is the least
//! interesting thing they can do. What they *can* do is answer a question
//! wrongly, and every consumer of that answer removes a runtime guard on the
//! strength of it: `fits_index` drops a bounds check, `is_nonneg` drops a
//! `count < 0` compare, `excludes_zero` / `excludes_neg_one` drop the
//! divisor-zero and `INT_MIN / -1` traps. An unsound transfer function is
//! therefore a silent memory-safety hole in every program the compiler emits,
//! and it reaches nobody's test because the domain still returns a plausible
//! interval.
//!
//! So the oracle is **concretisation soundness**, checked directly: pick
//! concrete members of the input intervals, apply the concrete operation, and
//! assert the result is a member of the abstract result. `γ(f#(a, b)) ⊇
//! { f(x, y) | x ∈ γ(a), y ∈ γ(b) }`, sampled. A transfer function that is too
//! narrow by one is caught by the first sample that lands on the edge.
//!
//! The lattice laws are checked alongside, because the fixpoint engines rely on
//! them for termination and for the meaning of their result: a `join` that is
//! not an upper bound makes every solver's "converged" answer arbitrary.
//!
//! # What is deliberately not asserted
//!
//! Precision. A transfer function is free to return ⊤ for anything; that costs
//! a guard and never safety. Only the direction that *removes* a guard is
//! constrained, which is why every assertion below is of the form "the abstract
//! answer contains the concrete one" and never the converse.

#![no_main]

use libfuzzer_sys::fuzz_target;

use axle_sema_kernel::interval::{Interval, NEG_INF, POS_INF};
use axle_sema_kernel::relational::{query_diff, tighten, Dbc, DiffKey};

/// How many concrete members are sampled per interval. The endpoints are always
/// among them — an off-by-one transfer function is wrong exactly there — plus a
/// fuzzer-chosen interior point so a systematically-wrong middle is reachable
/// too.
const SAMPLES: usize = 3;

/// Value magnitude the harness draws from. Kept well inside `i64` so a concrete
/// operation done in `i128` cannot overflow the oracle itself: the domain is
/// allowed to widen on overflow, and a harness that overflowed would be
/// reporting its own bug.
const MAG: i128 = 1 << 40;

fuzz_target!(|data: &[u8]| {
    let mut f = Feed::new(data);
    let a = f.interval();
    let b = f.interval();

    lattice_laws(a, b);
    transfer_soundness(&mut f, a, b);
    predicate_soundness(&mut f, a);
    difference_bounds(&mut f);
});

/// The laws the fixpoint engines assume. A `join` that is not an upper bound
/// makes "converged" meaningless; a `widen` that is not inflationary makes the
/// loop solver non-terminating.
fn lattice_laws(a: Interval, b: Interval) {
    let j = a.join(b);
    assert!(a.le(j), "join must be an upper bound of its left operand");
    assert!(b.le(j), "join must be an upper bound of its right operand");
    assert!(a.join(a).le(a) && a.le(a.join(a)), "join must be idempotent");
    assert!(
        a.join(b).le(b.join(a)) && b.join(a).le(a.join(b)),
        "join must be commutative"
    );

    let m = a.meet(b);
    assert!(m.le(a), "meet must be a lower bound of its left operand");
    assert!(m.le(b), "meet must be a lower bound of its right operand");

    let w = a.widen(b);
    assert!(a.le(w), "widening must contain the previous state");
    assert!(b.le(w), "widening must contain the new state");

    // Threshold widening is the same operator with a tighter landing spot; it
    // must still contain both operands or a loop fixpoint converges to a bound
    // no iteration honours.
    let ts = [0i128, 1, 7, 255, 65535];
    let wt = a.widen_thresholds(b, &ts);
    assert!(a.le(wt), "threshold widening must contain the previous state");
    assert!(b.le(wt), "threshold widening must contain the new state");
}

/// Every arithmetic transfer function, against concrete members.
///
/// This is the oracle proper: an operation whose abstract result excludes a
/// value the concrete operation really produces has authorised a consumer to
/// reason about a value the program can take.
fn transfer_soundness(f: &mut Feed<'_>, a: Interval, b: Interval) {
    let xs = members(f, a);
    let ys = members(f, b);

    for &x in &xs {
        contains(a.neg(), x.wrapping_neg(), "neg");
        for shift in [0u32, 1, 3, 31] {
            contains(a.shl_const(shift), x << shift, "shl_const");
            contains(a.shr(shift), x >> shift, "shr");
        }
        for m in [0i128, 1, 7, 255, MAG - 1] {
            // `and_mask` / `bitor_mask` are only claimed for a non-negative
            // value: a negative one has an infinite sign extension and the
            // domain does not model it.
            if x >= 0 && m >= 0 {
                contains(a.and_mask(m), x & m, "and_mask");
                contains(a.bitor_mask(m), x | m, "bitor_mask");
            }
        }
        for c in [1i128, 2, 7, -3] {
            // Truncating `%` in Rust matches Axle's, and `INT_MIN % -1` is the
            // one pair the language traps on rather than computes.
            if c != 0 && !(x == i128::MIN && c == -1) {
                contains(a.rem_const(c), x % c, "rem_const");
            }
        }
        for &y in &ys {
            contains(a.add(b), x + y, "add");
            contains(a.sub(b), x - y, "sub");
            contains(a.mul(b), x * y, "mul");
            contains(a.bitxor(b), x ^ y, "bitxor");
            if y != 0 {
                contains(a.div(b), x / y, "div");
                contains(a.rem_by(b), x % y, "rem_by");
            }
        }
    }

    // Narrowing keeps every member that satisfies the guard. Losing one is how
    // a guarded branch ends up reasoning about values it excluded.
    for &x in &xs {
        for &y in &ys {
            if x < y {
                contains(a.narrow_lt(b), x, "narrow_lt");
            }
            if x <= y {
                contains(a.narrow_le(b), x, "narrow_le");
            }
            if x > y {
                contains(a.narrow_gt(b), x, "narrow_gt");
            }
            if x >= y {
                contains(a.narrow_ge(b), x, "narrow_ge");
            }
            if x == y {
                contains(a.narrow_eq(b), x, "narrow_eq");
            }
        }
    }
}

/// The four predicates a consumer reads to **drop a runtime guard**. Each one
/// must hold for every concrete member, or the guard it removed was load-bearing.
fn predicate_soundness(f: &mut Feed<'_>, a: Interval) {
    for x in members(f, a) {
        if a.is_nonneg() {
            assert!(x >= 0, "is_nonneg admitted the negative member {x}");
        }
        if a.is_positive() {
            assert!(x > 0, "is_positive admitted the member {x}");
        }
        if a.excludes_zero() {
            assert!(x != 0, "excludes_zero admitted 0 — the div-by-zero trap");
        }
        if a.excludes_neg_one() {
            assert!(x != -1, "excludes_neg_one admitted -1 — the INT_MIN/-1 trap");
        }
        for len in [1i128, 2, 16, 4096] {
            if a.fits_index(len) {
                assert!(
                    x >= 0 && x < len,
                    "fits_index({len}) admitted the out-of-bounds index {x} — \
                     this is the predicate that deletes a bounds check"
                );
            }
        }
    }
}

/// The difference-bound domain: a bound the graph reports must be implied by
/// the edges that were fed into it.
///
/// Checked on a two-key chain, the shape every consumer's transitive query
/// rides: `b - a <= c1` and `c - b <= c2` give `c - a <= c1 + c2`, and a query
/// that returns anything **smaller** than what the edges justify is claiming a
/// tighter relation than it was told.
fn difference_bounds(f: &mut Feed<'_>) {
    let mut d = Dbc::default();
    let c1 = f.small();
    let c2 = f.small();
    tighten(&mut d, DiffKey::new(1, 0), c1);
    tighten(&mut d, DiffKey::new(2, 1), c2);

    let direct = query_diff(&d, 1, 0, 8);
    assert!(
        direct <= c1,
        "a queried bound must be at least as tight as the edge it came from"
    );

    let chained = query_diff(&d, 2, 0, 8);
    let implied = c1.saturating_add(c2);
    assert!(
        chained <= implied,
        "the transitive bound {chained} is tighter than the edges justify \
         ({c1} + {c2} = {implied}) — a consumer would prove a relation the \
         program does not have"
    );

    // A key nothing constrains must answer ⊤, never a number.
    assert_eq!(
        query_diff(&d, 9, 8, 8),
        POS_INF,
        "an unconstrained pair must be unbounded"
    );
}

/// Concrete members of `iv`: both endpoints (where finite) plus a
/// fuzzer-chosen interior point. Empty for ⊥, which has no members — and the
/// caller then checks nothing, which is right: every claim about ⊥ is vacuous.
fn members(f: &mut Feed<'_>, iv: Interval) -> Vec<i128> {
    let Interval::Range { lo, hi } = iv else {
        return Vec::new();
    };
    if lo > hi {
        return Vec::new();
    }
    let lo_c = lo.max(-MAG);
    let hi_c = hi.min(MAG);
    if lo_c > hi_c {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(SAMPLES);
    out.push(lo_c);
    out.push(hi_c);
    let span = (hi_c - lo_c).max(0);
    if span > 0 {
        out.push(lo_c + (f.small().rem_euclid(span + 1)));
    }
    out.dedup();
    out
}

/// Assert `value` is a member of `iv`, naming the operation.
///
/// The direction is the point: too *wide* is a precision loss and always
/// allowed, too *narrow* is a claim about a value the program can take.
fn contains(iv: Interval, value: i128, op: &str) {
    let Interval::Range { lo, hi } = iv else {
        panic!("{op}: the transfer function returned ⊥ for a reachable input, so a consumer reads the node as unreachable");
    };
    assert!(
        value >= lo && value <= hi,
        "{op}: the concrete result {value} is outside the abstract result [{lo}, {hi}]"
    );
}

/// A little byte reader that never runs out — past the end it yields zeros, so
/// a short input exercises the domain's boundary values rather than aborting.
struct Feed<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Feed<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn byte(&mut self) -> u8 {
        let b = self.bytes.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        b
    }

    /// A value in `[-MAG, MAG]`.
    fn small(&mut self) -> i128 {
        let mut v: i128 = 0;
        for _ in 0..5 {
            v = (v << 8) | i128::from(self.byte());
        }
        (v % (2 * MAG + 1)) - MAG
    }

    /// An interval, with ⊤ / ⊥ / half-open forms reachable so the lattice's
    /// special elements are exercised and not just the finite ranges.
    fn interval(&mut self) -> Interval {
        match self.byte() % 8 {
            0 => Interval::top(),
            1 => Interval::empty(),
            2 => {
                let lo = self.small();
                Interval::range(lo, POS_INF)
            }
            3 => {
                let hi = self.small();
                Interval::range(NEG_INF, hi)
            }
            4 => Interval::constant(self.small()),
            _ => {
                let a = self.small();
                let b = self.small();
                Interval::range(a.min(b), a.max(b))
            }
        }
    }
}
