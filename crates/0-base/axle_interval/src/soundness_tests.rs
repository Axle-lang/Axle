//! Adversarial soundness, algebra and termination properties for [`Interval`].
//!
//! The question a hand-picked example cannot answer is the only one that
//! matters here: does the abstract result contain **every** concrete result?
//! A transfer that is one value too tight lets a consumer elide a bounds or a
//! divisor guard that was protecting a real access, and nothing goes red — the
//! binary simply stops honouring the semantics that were verified.
//!
//! So every operation is confronted with brute force: the domain is enumerated
//! over an endpoint ladder that includes both sentinels, and each abstract
//! result is checked against every concrete pair in a window around zero. The
//! lattice laws, the monotonicity a fixpoint's convergence argument rests on,
//! and the termination of the widening / narrowing chains are checked the same
//! way, over the same enumeration.
//!
//! Split from `tests.rs`'s suite rather than appended to it: this file carries the
//! *properties*, that one the worked examples, and a property that fails names
//! the pair that broke it without a reader having to find it among examples.

use axle_common::IntKind;

use super::*;

// ─────────────────────────────────────────────────────────────────────
// Harness
// ─────────────────────────────────────────────────────────────────────

/// Endpoint ladder. Symmetric around zero and carrying both sentinels: a bound
/// derived from `hi` alone — the classic bitwise approximation — has to face a
/// `lo` of the same magnitude with the opposite sign.
const LADDER: [i128; 13] = [NEG_INF, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, POS_INF];

/// The window the concrete members of an interval are drawn from. Wider than
/// the finite ladder, so an unbounded endpoint still yields test points past
/// every finite endpoint the ladder can express.
const WINDOW: i128 = 7;

/// Every interval representable over [`LADDER`]: ⊥ plus each `lo <= hi` pair.
fn all_intervals() -> Vec<Interval> {
    let mut v = vec![Interval::Empty];
    for &lo in &LADDER {
        for &hi in &LADDER {
            if lo <= hi {
                v.push(Interval::Range { lo, hi });
            }
        }
    }
    v
}

/// The concrete integers of `iv` inside `[-WINDOW, WINDOW]`. An unbounded
/// endpoint contributes the whole window on that side — which is what makes a
/// transfer that forgets ±∞ is not a number fail here rather than in a binary.
fn members(iv: Interval) -> Vec<i128> {
    match iv {
        Interval::Empty => vec![],
        Interval::Range { lo, hi } => (lo.max(-WINDOW)..=hi.min(WINDOW)).collect(),
    }
}

/// `z ∈ iv`, reading the sentinels as the bounds they are.
fn contains(iv: Interval, z: i128) -> bool {
    match iv {
        Interval::Empty => false,
        Interval::Range { lo, hi } => lo <= z && z <= hi,
    }
}

/// Soundness of a binary transfer: every concrete result lands in the abstract
/// one. `conc` answers `None` where the concrete operation produces no value
/// (division / remainder by zero), since a trap contributes nothing to the
/// result set.
fn assert_sound_binary(
    name: &str,
    abs: impl Fn(Interval, Interval) -> Interval,
    conc: impl Fn(i128, i128) -> Option<i128>,
) {
    let ivs = all_intervals();
    for &a in &ivs {
        for &b in &ivs {
            let r = abs(a, b);
            for x in members(a) {
                for y in members(b) {
                    if let Some(z) = conc(x, y) {
                        assert!(
                            contains(r, z),
                            "unsound {name}: {a:?} ⊙ {b:?} = {r:?} excludes {x}⊙{y}={z}"
                        );
                    }
                }
            }
        }
    }
}

/// Monotonicity in both arguments — the property a fixpoint's ascending-chain
/// argument rests on. A non-monotone transfer still terminates under a budget,
/// but converges to an order-dependent answer, so where it does not hold the
/// interface must say so rather than the test quietly not asking.
fn assert_monotone_binary(name: &str, f: impl Fn(Interval, Interval) -> Interval) {
    let ivs = all_intervals();
    for &a in &ivs {
        for &a2 in &ivs {
            if !a.le(a2) {
                continue;
            }
            for &b in &ivs {
                assert!(
                    f(a, b).le(f(a2, b)),
                    "{name} not monotone in arg1: {a:?} ⊑ {a2:?} but {:?} ⋢ {:?}",
                    f(a, b),
                    f(a2, b)
                );
                assert!(
                    f(b, a).le(f(b, a2)),
                    "{name} not monotone in arg2: {a:?} ⊑ {a2:?} but {:?} ⋢ {:?}",
                    f(b, a),
                    f(b, a2)
                );
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// The lattice itself — order axioms and the join / meet algebra.
// A domain whose order is not a partial order makes every ⊑ assertion
// below meaningless, so it is established first.
// ─────────────────────────────────────────────────────────────────────

#[test]
fn test_le_over_the_whole_domain_is_a_partial_order() {
    let ivs = all_intervals();
    for &a in &ivs {
        assert!(a.le(a), "⊑ not reflexive at {a:?}");
        for &b in &ivs {
            if a.le(b) && b.le(a) {
                assert_eq!(a, b, "⊑ not antisymmetric: {a:?} and {b:?}");
            }
            for &c in &ivs {
                if a.le(b) && b.le(c) {
                    assert!(a.le(c), "⊑ not transitive: {a:?} ⊑ {b:?} ⊑ {c:?}");
                }
            }
        }
    }
}

#[test]
fn test_le_against_concrete_membership_agrees_with_set_inclusion() {
    // The order is not a spelling convention: `a ⊑ b` must mean every value of
    // `a` is a value of `b`. An order that disagreed with inclusion would make
    // every sound-looking `⊑` assertion below prove nothing at all.
    for a in all_intervals() {
        for b in all_intervals() {
            if a.le(b) {
                for x in members(a) {
                    assert!(contains(b, x), "{a:?} ⊑ {b:?} but {b:?} excludes {x}");
                }
            }
        }
    }
}

#[test]
fn test_join_and_meet_over_every_triple_are_commutative_associative_idempotent() {
    let ivs = all_intervals();
    for &a in &ivs {
        assert_eq!(a.join(a), a, "join not idempotent at {a:?}");
        assert_eq!(a.meet(a), a, "meet not idempotent at {a:?}");
        for &b in &ivs {
            assert_eq!(a.join(b), b.join(a), "join not commutative: {a:?} {b:?}");
            assert_eq!(a.meet(b), b.meet(a), "meet not commutative: {a:?} {b:?}");
            for &c in &ivs {
                assert_eq!(
                    a.join(b).join(c),
                    a.join(b.join(c)),
                    "join not associative: {a:?} {b:?} {c:?}"
                );
                assert_eq!(
                    a.meet(b).meet(c),
                    a.meet(b.meet(c)),
                    "meet not associative: {a:?} {b:?} {c:?}"
                );
            }
        }
    }
}

#[test]
fn test_join_and_meet_are_the_least_upper_and_greatest_lower_bounds() {
    // "⊒ both" is only half the contract, and the half a too-wide join also
    // satisfies: a `join` returning ⊤ everywhere would pass an upper-bound
    // check and destroy every analysis riding it. The minimality half is what
    // forbids that.
    let ivs = all_intervals();
    for &a in &ivs {
        for &b in &ivs {
            let j = a.join(b);
            let m = a.meet(b);
            assert!(a.le(j) && b.le(j), "join {a:?}⊔{b:?}={j:?} is not an ub");
            assert!(m.le(a) && m.le(b), "meet {a:?}⊓{b:?}={m:?} is not a lb");
            for &c in &ivs {
                if a.le(c) && b.le(c) {
                    assert!(j.le(c), "join {j:?} is not least: {c:?} is smaller");
                }
                if c.le(a) && c.le(b) {
                    assert!(c.le(m), "meet {m:?} is not greatest: {c:?} is larger");
                }
            }
        }
    }
}

#[test]
fn test_join_meet_absorption_and_the_bottom_top_units_hold() {
    let ivs = all_intervals();
    for &a in &ivs {
        for &b in &ivs {
            assert_eq!(a.join(a.meet(b)), a, "absorption ⊔⊓ fails at {a:?} {b:?}");
            assert_eq!(a.meet(a.join(b)), a, "absorption ⊓⊔ fails at {a:?} {b:?}");
        }
        assert_eq!(a.join(Interval::empty()), a, "⊥ is not the join unit");
        assert_eq!(a.meet(Interval::top()), a, "⊤ is not the meet unit");
        assert_eq!(a.meet(Interval::empty()), Interval::empty());
        assert_eq!(a.join(Interval::top()), Interval::top());
    }
}

// ─────────────────────────────────────────────────────────────────────
// Predicates. Each is read by a consumer that ELIDES a guard on the
// strength of a `true`, so a `true` that is not implied by every
// concrete member is a removed check on a real access.
// ─────────────────────────────────────────────────────────────────────

#[test]
fn test_every_predicate_answering_true_holds_of_every_concrete_member() {
    for iv in all_intervals() {
        let ms = members(iv);
        if iv.is_nonneg() {
            assert!(ms.iter().all(|&x| x >= 0), "is_nonneg lies about {iv:?}");
        }
        if iv.is_positive() {
            assert!(ms.iter().all(|&x| x >= 1), "is_positive lies about {iv:?}");
        }
        if iv.excludes_zero() {
            assert!(
                ms.iter().all(|&x| x != 0),
                "excludes_zero lies about {iv:?}"
            );
        }
        if iv.excludes_neg_one() {
            assert!(
                ms.iter().all(|&x| x != -1),
                "excludes_neg_one lies about {iv:?}"
            );
        }
        for len in 0..=6i128 {
            if iv.fits_index(len) {
                assert!(
                    ms.iter().all(|&x| x >= 0 && x < len),
                    "fits_index({len}) lies about {iv:?}"
                );
            }
        }
    }
}

#[test]
fn test_fits_index_of_a_zero_or_negative_length_admits_nothing_but_bottom() {
    // An empty array admits no index at all; a "length" that is negative is a
    // caller error, and answering `true` there would elide the bounds check on
    // every access to it.
    assert!(!Interval::constant(0).fits_index(0));
    assert!(!Interval::range(0, 0).fits_index(-1));
    assert!(Interval::empty().fits_index(0), "⊥ indexes vacuously");
}

#[test]
fn test_fit_in_over_every_int_kind_answers_top_for_a_bound_that_can_leave_it() {
    // Both directions over every kind: a bound inside the window survives
    // unchanged, a bound that leaves it on either side becomes ⊤. Keeping only
    // the first direction would let a wrapping bound through as if proven.
    for kind in IntKind::ALL {
        let win = Interval::of_kind(kind);
        assert_eq!(win.fit_in(kind), win, "the window itself must fit {kind:?}");
        let over = Interval::range(kind.min(), kind.max().saturating_add(1));
        assert_eq!(over.fit_in(kind), Interval::top(), "hi escapes {kind:?}");
        let under = Interval::range(kind.min().saturating_sub(1), kind.max());
        assert_eq!(under.fit_in(kind), Interval::top(), "lo escapes {kind:?}");
        assert_eq!(Interval::top().fit_in(kind), Interval::top());
        assert_eq!(Interval::empty().fit_in(kind), Interval::empty());
    }
}

#[test]
fn test_fit_in_over_the_whole_domain_never_returns_a_tighter_bound() {
    // The one direction an abstraction may never take. `fit_in` either keeps
    // the interval or widens it to ⊤; a wrapped window would be tighter and
    // would exclude a reachable value.
    for kind in IntKind::ALL {
        for iv in all_intervals() {
            assert!(
                iv.le(iv.fit_in(kind)),
                "fit_in({kind:?}) tightened {iv:?} to {:?}",
                iv.fit_in(kind)
            );
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// Arithmetic transfers.
// ─────────────────────────────────────────────────────────────────────

#[test]
fn test_arithmetic_transfers_over_every_interval_pair_are_sound() {
    assert_sound_binary("add", |a, b| a.add(b), |x, y| Some(x + y));
    assert_sound_binary("sub", |a, b| a.sub(b), |x, y| Some(x - y));
    assert_sound_binary("mul", |a, b| a.mul(b), |x, y| Some(x * y));
    assert_sound_binary(
        "div",
        |a, b| a.div(b),
        |x, y| if y == 0 { None } else { Some(x / y) },
    );
    assert_sound_binary(
        "rem_by",
        |a, b| a.rem_by(b),
        |x, y| if y == 0 { None } else { Some(x % y) },
    );
}

#[test]
fn test_arithmetic_transfers_over_every_ordered_pair_are_monotone() {
    assert_monotone_binary("add", |a, b| a.add(b));
    assert_monotone_binary("sub", |a, b| a.sub(b));
    assert_monotone_binary("mul", |a, b| a.mul(b));
    assert_monotone_binary("div", |a, b| a.div(b));
}

#[test]
fn test_rem_by_is_monotone_in_the_dividend_and_deliberately_not_in_the_divisor() {
    // Monotone where a fixpoint needs it — in the dividend, the argument a loop
    // grows. In the divisor it is deliberately not: a singleton divisor takes
    // the tighter `[0, |c|-1]` path and a wider one falls back to `[0, hi]`,
    // and `[0, 99]` is not ⊑ `[0, 10]`. Both are sound; the pair is pinned here
    // so the non-monotonicity is a stated property of the interface rather than
    // something a consumer discovers as an order-dependent fixpoint.
    let ivs = all_intervals();
    for &a in &ivs {
        for &a2 in &ivs {
            if !a.le(a2) {
                continue;
            }
            for &b in &ivs {
                assert!(
                    a.rem_by(b).le(a2.rem_by(b)),
                    "rem_by not monotone in the dividend: {a:?} ⊑ {a2:?} under {b:?}"
                );
            }
        }
    }
    // The remainder is below both the divisor and the dividend, so the smaller
    // of the two bounds it; a zero divisor leaves only the dividend's bound.
    let dividend = Interval::range(0, 10);
    assert_eq!(
        dividend.rem_by(Interval::constant(100)),
        Interval::range(0, 10)
    );
    assert_eq!(
        dividend.rem_by(Interval::range(100, 101)),
        Interval::range(0, 10)
    );
    let wide = Interval::range(0, 200);
    assert_eq!(wide.rem_by(Interval::constant(100)), Interval::range(0, 99));
    assert_eq!(
        wide.rem_by(Interval::range(100, 101)),
        Interval::range(0, 100)
    );
}

#[test]
fn test_rem_const_of_a_small_dividend_is_capped_by_the_dividend() {
    // Reddens when the bound is `[0, |c| - 1]` whatever the dividend: `[0, 5] % 10`
    // is `[0, 5]`, and the wider answer loses a proof the dividend alone gave.
    assert_eq!(Interval::range(0, 5).rem_const(10), Interval::range(0, 5));
    assert_eq!(Interval::range(0, 50).rem_const(10), Interval::range(0, 9));
}

#[test]
fn test_rem_by_a_variable_divisor_bounds_a_possibly_negative_dividend() {
    // Reddens when a possibly-negative dividend over a variable divisor is ⊤: the
    // remainder is below the largest divisor magnitude and the dividend's own.
    assert_eq!(
        Interval::range(-100, 100).rem_by(Interval::range(2, 5)),
        Interval::range(-4, 4)
    );
    assert_eq!(
        Interval::range(-100, 100).rem_by(Interval::range(-7, -2)),
        Interval::range(-6, 6)
    );
    assert_eq!(
        Interval::range(-100, -1).rem_by(Interval::range(2, 5)),
        Interval::range(-4, 0)
    );
    assert_eq!(
        Interval::range(-3, 100).rem_by(Interval::range(2, 50)),
        Interval::range(-3, 49)
    );
}

#[test]
fn test_neg_over_the_whole_domain_is_sound_and_involutive() {
    for iv in all_intervals() {
        let r = iv.neg();
        for x in members(iv) {
            assert!(contains(r, -x), "neg {iv:?} = {r:?} excludes {}", -x);
        }
        assert_eq!(iv.neg().neg(), iv, "neg is not involutive at {iv:?}");
    }
}

#[test]
fn test_neg_of_the_sentinels_swaps_them_instead_of_wrapping() {
    // `NEG_INF` *is* `i128::MIN`, whose bare negation overflows. The sentinel
    // must map to `+∞`, not to itself via a wrap — the wrap would answer
    // `[-∞, -∞]` for `-[-∞, 0]` and claim an upper bound where there is none.
    assert_eq!(Interval::top().neg(), Interval::top());
    assert_eq!(
        Interval::range(NEG_INF, 0).neg(),
        Interval::range(0, POS_INF)
    );
    assert_eq!(
        Interval::range(0, POS_INF).neg(),
        Interval::range(NEG_INF, 0)
    );
}

#[test]
fn test_add_and_mul_of_enormous_finite_bounds_saturate_instead_of_wrapping() {
    // The parent's `sat_*` helpers claim no operation can wrap. A plain i128
    // multiply here would produce a small — and therefore *tighter* — bound,
    // which is the direction that removes a guard.
    let huge = Interval::constant(i128::MAX / 2);
    let quad = huge.mul(Interval::constant(4));
    assert!(
        matches!(quad, Interval::Range { hi: POS_INF, .. }),
        "an overflowing product must be unbounded above, got {quad:?}"
    );
    assert!(
        !matches!(quad, Interval::Range { lo, .. } if lo < 0),
        "an overflowing product of positives must not wrap negative: {quad:?}"
    );
    let low = Interval::constant(i128::MIN / 2 - 1);
    let sum = low.add(low);
    assert!(
        matches!(sum, Interval::Range { lo: NEG_INF, .. }),
        "an underflowing sum must be unbounded below, got {sum:?}"
    );
    assert!(
        !matches!(sum, Interval::Range { hi, .. } if hi > 0),
        "an underflowing sum of negatives must not wrap positive: {sum:?}"
    );
    let diff = Interval::constant(i128::MAX / 2).sub(Interval::constant(i128::MIN / 2));
    assert!(
        matches!(diff, Interval::Range { hi: POS_INF, .. }),
        "an overflowing difference must be unbounded above, got {diff:?}"
    );
}

#[test]
fn test_every_transfer_given_bottom_answers_bottom() {
    // ⊥ is "this point does not execute", not "this value is unknown".
    // Answering ⊤ for it lets a contradictory path license an unbounded value;
    // answering a *bound* for it lets a contradiction prove anything at all.
    let e = Interval::empty();
    let some = Interval::range(1, 9);
    for other in [e, some, Interval::top()] {
        assert_eq!(e.add(other), e, "add");
        assert_eq!(e.sub(other), e, "sub");
        assert_eq!(e.mul(other), e, "mul");
        assert_eq!(e.div(other), e, "div");
        assert_eq!(e.rem_by(other), e, "rem_by");
        assert_eq!(e.bitand(other), e, "bitand");
        assert_eq!(e.bitor(other), e, "bitor");
        assert_eq!(e.bitxor(other), e, "bitxor");
        assert_eq!(some.add(e), e, "add rhs");
        assert_eq!(some.sub(e), e, "sub rhs");
        assert_eq!(some.mul(e), e, "mul rhs");
        assert_eq!(some.div(e), e, "div rhs");
        assert_eq!(some.rem_by(e), e, "rem_by rhs");
        assert_eq!(some.bitand(e), e, "bitand rhs");
        assert_eq!(some.bitor(e), e, "bitor rhs");
        assert_eq!(some.bitxor(e), e, "bitxor rhs");
    }
    assert_eq!(e.neg(), e);
    assert_eq!(e.shr(3), e);
    assert_eq!(e.shl_const(3), e);
    assert_eq!(e.rem_const(7), e);
    assert_eq!(e.and_mask(7), e);
    assert_eq!(e.ushr_by(Interval::constant(1)), e);
}

// ─────────────────────────────────────────────────────────────────────
// Remainder. The sign rule is the classic modelling error: in Rust and
// in LLVM `%` takes the sign of the DIVIDEND, so `(-7) % 3 == -1` and
// not `2`. A transfer that assumed the mathematical modulus would bound
// a negative dividend's remainder to `[0, |c|-1]` — excluding every
// value it can actually take.
// ─────────────────────────────────────────────────────────────────────

#[test]
fn test_rem_const_of_a_negative_dividend_follows_the_dividend_sign() {
    assert_eq!((-7i128) % 3, -1, "the language rule this transfer models");
    let neg = Interval::constant(-7);
    let r = neg.rem_const(3);
    assert!(
        contains(r, -1),
        "rem_const(3) of [-7,-7] = {r:?} excludes -1"
    );
    assert!(
        !r.is_nonneg(),
        "a possibly-negative dividend must not yield a non-negative bound: {r:?}"
    );
}

#[test]
fn test_rem_const_of_a_negative_constant_bounds_by_its_magnitude() {
    // `x % -3` has the same magnitude window as `x % 3`; a transfer reading the
    // constant's sign instead of its magnitude would answer ⊥ or an inverted
    // window here.
    assert_eq!(
        Interval::range(0, POS_INF).rem_const(-3),
        Interval::range(0, 2)
    );
    assert_eq!(Interval::top().rem_const(-3), Interval::range(-2, 2));
    for c in [-5i128, -3, -1, 1, 3, 5] {
        for iv in all_intervals() {
            let r = iv.rem_const(c);
            for x in members(iv) {
                assert!(
                    contains(r, x % c),
                    "rem_const({c}) of {iv:?} = {r:?} excludes {}",
                    x % c
                );
            }
        }
    }
}

#[test]
fn test_rem_const_of_a_zero_or_infinite_constant_refuses_to_bound() {
    // `% 0` traps and `% ±∞` has no modulus: neither may yield a finite window
    // a caller could elide a guard on.
    assert_eq!(Interval::range(0, 10).rem_const(0), Interval::top());
    assert_eq!(Interval::top().rem_const(POS_INF), Interval::top());
    assert_eq!(Interval::top().rem_const(NEG_INF), Interval::top());
    assert_eq!(
        Interval::range(0, 10).rem_const(POS_INF),
        Interval::range(0, POS_INF)
    );
    // `NEG_INF` is `i128::MIN`: `.abs()` on it overflows, so the sentinel must
    // be intercepted before the magnitude is taken.
    assert_eq!(
        Interval::range(0, 10).rem_const(NEG_INF),
        Interval::range(0, POS_INF)
    );
}

#[test]
fn test_div_and_rem_of_int_min_by_minus_one_leave_the_source_window() {
    // `INT_MIN / -1` overflows in every signed machine width — the case a
    // div-guard elision must never assume away. In i128 endpoint arithmetic the
    // quotient is representable, so the transfer answers the mathematical
    // value; what makes that safe is that the value does not fit the source
    // window, so `fit_in` answers ⊤ and no caller can read a bound off it.
    let int_min = Interval::constant(i64::MIN as i128);
    let minus_one = Interval::constant(-1);
    let q = int_min.div(minus_one);
    assert_eq!(q, Interval::constant(-(i64::MIN as i128)));
    assert_eq!(
        q.fit_in(IntKind::I64),
        Interval::top(),
        "the overflowing quotient must not survive as a bound in its own width"
    );
    // The remainder is mathematically 0 and stays inside the window.
    assert_eq!(int_min.rem_by(minus_one), Interval::constant(0));
    assert!(!minus_one.excludes_neg_one(), "-1 is the trapping divisor");
    assert!(
        !Interval::range(-2, 3).excludes_neg_one(),
        "a divisor range straddling -1 must not claim to exclude it"
    );
}

// ─────────────────────────────────────────────────────────────────────
// Division. The divisor's zero is peeled because a trap produces no
// value; every other shape falls back to a magnitude bound.
// ─────────────────────────────────────────────────────────────────────

#[test]
fn test_div_by_a_divisor_that_can_only_be_zero_is_bottom_not_top() {
    // Every division traps ⇒ the result set is empty. Answering ⊤ would be
    // sound and useless; answering a *bound* would be neither.
    assert_eq!(
        Interval::range(1, 9).div(Interval::constant(0)),
        Interval::empty()
    );
    assert_eq!(
        Interval::top().div(Interval::constant(0)),
        Interval::empty()
    );
}

#[test]
fn test_div_by_a_divisor_straddling_zero_keeps_both_signs() {
    // `[0, d]` peels to `[1, d]` and keeps its sign; `[-c, d]` cannot — the
    // surviving set is two pieces, and an interval claiming one sign for it
    // would exclude every quotient coming from the other piece.
    let r = Interval::range(-3, 3).div(Interval::range(-2, 3));
    for x in -3..=3i128 {
        for y in [-2i128, -1, 1, 2, 3] {
            assert!(contains(r, x / y), "{r:?} excludes {x}/{y}");
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// Bitwise and shifts. `bitand` / `bitor` / `bitxor` take intervals, not
// constants, and the interval forms had no exhaustive check: a bound
// derived from `hi` alone is sound only while both operands stay
// non-negative, and every ladder range that crosses zero is the
// counter-example.
// ─────────────────────────────────────────────────────────────────────

#[test]
fn test_bitwise_transfers_over_every_interval_pair_are_sound() {
    assert_sound_binary("bitand", |a, b| a.bitand(b), |x, y| Some(x & y));
    assert_sound_binary("bitor", |a, b| a.bitor(b), |x, y| Some(x | y));
    assert_sound_binary("bitxor", |a, b| a.bitxor(b), |x, y| Some(x ^ y));
}

#[test]
fn test_bitwise_transfers_over_every_ordered_pair_are_monotone() {
    assert_monotone_binary("bitand", |a, b| a.bitand(b));
    assert_monotone_binary("bitor", |a, b| a.bitor(b));
    assert_monotone_binary("bitxor", |a, b| a.bitxor(b));
}

#[test]
fn test_mask_projections_agree_with_the_interval_forms_they_project() {
    // The constant forms are projections, not second derivations. Two
    // derivations of one bound are two places to fix when the bound moves, and
    // one of them gets missed.
    for m in [-8i128, -1, 0, 1, 7, 1023] {
        for iv in all_intervals() {
            assert_eq!(
                iv.and_mask(m),
                iv.bitand(Interval::constant(m)),
                "and_mask({m}) diverges from bitand at {iv:?}"
            );
            assert_eq!(
                iv.bitor_mask(m),
                iv.bitor(Interval::constant(m)),
                "bitor_mask({m}) diverges from bitor at {iv:?}"
            );
        }
    }
    for a in all_intervals() {
        for b in all_intervals() {
            assert_eq!(a.bitand(b), b.bitand(a), "bitand not commutative");
            assert_eq!(a.bitor(b), b.bitor(a), "bitor not commutative");
            assert_eq!(a.bitxor(b), b.bitxor(a), "bitxor not commutative");
        }
    }
}

#[test]
fn test_bitand_of_two_negative_ranges_does_not_inherit_an_endpoint_bound() {
    // A negative mask has every high bit set, so `x & mask` is not bounded by
    // the mask: `-1 & 5 == 5` and `-8 & -1 == -8`. Reading `hi` off a negative
    // operand is the naive approximation, and it is unsound in both directions.
    let r = Interval::range(-8, -1).bitand(Interval::range(-8, -1));
    for x in -8..=-1i128 {
        for y in -8..=-1i128 {
            assert!(contains(r, x & y), "{r:?} excludes {x}&{y}={}", x & y);
        }
    }
    // A non-negative operand does bound the result, whatever the other side is.
    assert_eq!(
        Interval::range(NEG_INF, -1).bitand(Interval::range(0, 7)),
        Interval::range(0, 7)
    );
}

#[test]
fn test_bitor_and_bitxor_of_a_range_crossing_zero_refuse_to_bound() {
    // `-1 | 0 == -1`: a sign bit on either side makes the two's-complement OR
    // reach below any non-negative lower bound the endpoints suggest.
    assert_eq!(
        Interval::range(-1, 3).bitor(Interval::range(0, 3)),
        Interval::top()
    );
    assert_eq!(
        Interval::range(0, 3).bitxor(Interval::range(-1, 0)),
        Interval::top()
    );
}

#[test]
fn test_shift_transfers_over_every_count_range_are_sound() {
    // Rust panics on a shift count outside `0..bits`, so the concrete side is
    // defined only where the abstract side claims to model it. A count range
    // that is negative or too wide must answer ⊤ rather than a bound.
    for a in all_intervals() {
        for b in all_intervals() {
            let shl = a.shl_by(b);
            let shr = a.shr_by(b);
            let ushr = a.ushr_by(b);
            for x in members(a) {
                for y in members(b) {
                    if !(0..64).contains(&y) {
                        continue;
                    }
                    let k = y as u32;
                    assert!(
                        contains(shl, x << k),
                        "shl_by {a:?}<<{b:?}={shl:?} excludes {}",
                        x << k
                    );
                    assert!(
                        contains(shr, x >> k),
                        "shr_by {a:?}>>{b:?}={shr:?} excludes {}",
                        x >> k
                    );
                    if x >= 0 {
                        assert!(
                            contains(ushr, x >> k),
                            "ushr_by {a:?}>>>{b:?}={ushr:?} excludes {}",
                            x >> k
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn test_shift_by_an_invalid_count_range_refuses_to_bound() {
    // A negative count and a count at or past the i128 width are both outside
    // what the powers-of-two model covers; neither may yield a finite bound.
    let v = Interval::range(1, 4);
    assert_eq!(v.shl_by(Interval::constant(-1)), Interval::top());
    assert_eq!(v.shl_by(Interval::range(-1, 3)), Interval::top());
    assert_eq!(v.shl_by(Interval::constant(127)), Interval::top());
    assert_eq!(v.shl_by(Interval::range(0, POS_INF)), Interval::top());
    assert_eq!(v.shr_by(Interval::constant(-1)), Interval::top());
    assert_eq!(v.shr_by(Interval::range(0, POS_INF)), Interval::top());
}

#[test]
fn test_ushr_by_separates_a_possibly_negative_operand_from_an_unreachable_one() {
    // The logical shift of a negative value fills from the sign bit and yields
    // a large positive number the arithmetic shift does not describe, so a
    // possibly-negative operand is ⊤. ⊥ is a different answer: `is_nonneg`
    // holds vacuously for it, so the two must be separated before it is asked
    // — otherwise a contradiction licenses an unbounded value.
    assert_eq!(
        Interval::range(-1, 256).ushr_by(Interval::constant(1)),
        Interval::top()
    );
    assert_eq!(
        Interval::empty().ushr_by(Interval::constant(1)),
        Interval::empty()
    );
    assert_eq!(
        Interval::top().ushr_by(Interval::constant(0)),
        Interval::top()
    );
}

#[test]
fn test_shr_of_a_negative_range_keeps_the_sign_where_ushr_refuses_to() {
    // A test drawn only from non-negative values cannot tell the two apart:
    // above zero they coincide. `-1 >> k == -1` for every k is what separates
    // them, and it is why `ushr_by` refuses a negative operand instead of
    // reusing this bound.
    assert_eq!(Interval::constant(-1).shr(63), Interval::constant(-1));
    assert_eq!(Interval::range(-8, -1).shr(1), Interval::range(-4, -1));
    assert_eq!(
        Interval::range(NEG_INF, -1).shr(4),
        Interval::range(NEG_INF, -1)
    );
    assert_eq!(
        Interval::range(-8, -1).ushr_by(Interval::constant(1)),
        Interval::top(),
        "the logical shift of a negative value is not the arithmetic one"
    );
}

#[test]
fn test_shr_of_an_oversized_count_saturates_the_count_instead_of_panicking() {
    // A shift of 128 or more is UB for the machine and a panic for Rust's `>>`.
    // The endpoint helper clamps it, so the transfer answers the limit shift
    // rather than aborting the compiler.
    assert_eq!(Interval::constant(-1).shr(1000), Interval::constant(-1));
    assert_eq!(Interval::constant(1024).shr(1000), Interval::constant(0));
    assert_eq!(Interval::top().shr(1000), Interval::top());
}

#[test]
fn test_shl_of_an_overflowing_shift_stays_unbounded_above() {
    // The saturating multiply is what makes the hazard structurally absent: a
    // shifted endpoint cannot silently lose its high bits and come back as a
    // small — and therefore tighter — bound.
    let huge = Interval::constant(1i128 << 120);
    let shifted = huge.shl_by(Interval::constant(20));
    assert!(
        matches!(shifted, Interval::Range { hi: POS_INF, .. }),
        "an overflowing shift must be unbounded above, got {shifted:?}"
    );
    assert!(
        !matches!(shifted, Interval::Range { hi, .. } if hi < 1i128 << 120),
        "an overflowing shift must not answer a bound below its own input"
    );
    assert_eq!(Interval::constant(0).shl_const(200), Interval::constant(0));
    assert_eq!(Interval::range(1, 2).shl_const(200), Interval::top());
}

// ─────────────────────────────────────────────────────────────────────
// Branch narrowing. A narrowing that is one value too aggressive is
// exactly a guard that disappears: the value it dropped was reachable
// on that edge, and the consumer then proves a bound the program
// violates.
// ─────────────────────────────────────────────────────────────────────

/// A branch narrowing must drop no `x ∈ self` that has a witness `y ∈ bound`
/// satisfying the relation, and must never widen `self`.
fn assert_narrow_sound(
    name: &str,
    narrow: impl Fn(Interval, Interval) -> Interval,
    rel: impl Fn(i128, i128) -> bool,
) {
    for s in all_intervals() {
        for b in all_intervals() {
            let r = narrow(s, b);
            assert!(r.le(s), "{name}: {s:?} ▷ {b:?} = {r:?} is not ⊑ self");
            let ys = members(b);
            for x in members(s) {
                if ys.iter().any(|&y| rel(x, y)) {
                    assert!(
                        contains(r, x),
                        "{name}: {s:?} ▷ {b:?} = {r:?} dropped {x}, which has a witness"
                    );
                }
            }
        }
    }
}

#[test]
fn test_branch_narrowings_drop_no_value_that_has_a_witness() {
    assert_narrow_sound("narrow_lt", |s, b| s.narrow_lt(b), |x, y| x < y);
    assert_narrow_sound("narrow_le", |s, b| s.narrow_le(b), |x, y| x <= y);
    assert_narrow_sound("narrow_gt", |s, b| s.narrow_gt(b), |x, y| x > y);
    assert_narrow_sound("narrow_ge", |s, b| s.narrow_ge(b), |x, y| x >= y);
    assert_narrow_sound("narrow_eq", |s, b| s.narrow_eq(b), |x, y| x == y);
    assert_narrow_sound("narrow_ne", |s, b| s.narrow_ne(b), |x, y| x != y);
}

#[test]
fn test_strict_and_non_strict_narrowings_differ_by_exactly_one_endpoint() {
    // `<` keeps one value fewer than `<=` and `>` one fewer than `>=`. Reusing
    // the non-strict bound on the strict edge is the off-by-one that leaves an
    // `x < len` guard believing `x == len` is reachable — and, in the other
    // direction, proves `x <= len - 1` from `x <= len`.
    let s = Interval::range(0, 10);
    assert_eq!(s.narrow_lt(Interval::constant(5)), Interval::range(0, 4));
    assert_eq!(s.narrow_le(Interval::constant(5)), Interval::range(0, 5));
    assert_eq!(s.narrow_gt(Interval::constant(5)), Interval::range(6, 10));
    assert_eq!(s.narrow_ge(Interval::constant(5)), Interval::range(5, 10));
    // The whole interval is carved away when the edge is unsatisfiable.
    assert_eq!(s.narrow_lt(Interval::constant(0)), Interval::empty());
    assert_eq!(s.narrow_gt(Interval::constant(10)), Interval::empty());
}

#[test]
fn test_narrowing_against_an_infinite_bound_neither_wraps_nor_tightens() {
    // `bound.hi - 1` at `+∞` and `bound.lo + 1` at `−∞` are where a plain
    // `- 1` / `+ 1` wraps: the saturating helper must keep the sentinel, since
    // a wrapped `+∞ - 1` is `−∞` and would carve the whole interval away.
    let s = Interval::range(-5, 5);
    assert_eq!(s.narrow_lt(Interval::range(0, POS_INF)), s);
    assert_eq!(s.narrow_le(Interval::range(0, POS_INF)), s);
    assert_eq!(s.narrow_gt(Interval::range(NEG_INF, 0)), s);
    assert_eq!(s.narrow_ge(Interval::range(NEG_INF, 0)), s);
    assert_eq!(s.narrow_lt(Interval::empty()), Interval::empty());
    assert_eq!(s.narrow_gt(Interval::empty()), Interval::empty());
}

#[test]
fn test_narrow_ne_peels_only_a_singleton_sitting_on_an_endpoint() {
    // An interval carries no hole, so a disequality can only tighten where the
    // excluded value is at an end. Peeling an interior value would drop the
    // reachable values on both sides of it.
    assert_eq!(
        Interval::range(3, 10).narrow_ne(Interval::constant(3)),
        Interval::range(4, 10)
    );
    assert_eq!(
        Interval::range(3, 10).narrow_ne(Interval::constant(10)),
        Interval::range(3, 9)
    );
    assert_eq!(
        Interval::constant(3).narrow_ne(Interval::constant(3)),
        Interval::empty()
    );
    assert_eq!(
        Interval::range(0, 10).narrow_ne(Interval::constant(5)),
        Interval::range(0, 10)
    );
    assert_eq!(
        Interval::range(0, 10).narrow_ne(Interval::range(0, 1)),
        Interval::range(0, 10),
        "a non-singleton bound names no single value to peel"
    );
}

// ─────────────────────────────────────────────────────────────────────
// Widening and narrowing chains — the termination guarantee a loop
// fixpoint rides. A widening that does not stabilise hangs the
// compiler; a narrowing that can re-widen turns a descending sequence
// into an infinite one.
// ─────────────────────────────────────────────────────────────────────

#[test]
fn test_widen_over_every_pair_is_an_upper_bound_of_the_join() {
    for a in all_intervals() {
        for b in all_intervals() {
            assert!(
                a.join(b).le(a.widen(b)),
                "widen {a:?} ▽ {b:?} = {:?} is below the join {:?}",
                a.widen(b),
                a.join(b)
            );
        }
    }
}

#[test]
fn test_widen_of_an_ascending_chain_stabilises_within_two_endpoint_moves() {
    // Each endpoint can only go from finite to ∓∞, and there are two of them —
    // so an ascending chain fed to `widen` must settle in at most two moves
    // plus the settling step. A step that could bring an endpoint back would
    // make the loop below run forever, which is the failure this asserts away.
    for start in all_intervals() {
        let mut acc = start;
        for step in 0..8i128 {
            let grown = acc.join(Interval::range(-step, step));
            let next = acc.widen(grown);
            assert!(
                acc.le(next),
                "widen went down: {acc:?} ▽ {grown:?} = {next:?}"
            );
            if next == acc {
                break;
            }
            acc = next;
            assert!(step < 4, "widen chain from {start:?} did not stabilise");
        }
    }
}

#[test]
fn test_widen_thresholds_covers_the_join_and_climbs_its_ladder_only_upward() {
    let ladder = [-4i128, 0, 4, 16];
    for a in all_intervals() {
        for b in all_intervals() {
            let w = a.widen_thresholds(b, &ladder);
            assert!(
                a.join(b).le(w),
                "widen_thresholds {a:?} ▽ {b:?} = {w:?} is below the join"
            );
            assert!(a.le(w), "widen_thresholds went below its own input");
        }
    }
    // A hi a rung covers stops there instead of at +∞ — the modulus bound a
    // loop re-establishes every iteration surviving the fixpoint.
    assert_eq!(
        Interval::range(0, 2).widen_thresholds(Interval::range(0, 5), &ladder),
        Interval::range(0, 16)
    );
    // Past the last rung there is nothing left to snap to.
    assert_eq!(
        Interval::range(0, 2).widen_thresholds(Interval::range(0, 100), &ladder),
        Interval::range(0, POS_INF)
    );
    // An unsorted ladder must give the same answer: the rung is chosen by
    // value, not by position.
    assert_eq!(
        Interval::range(0, 2).widen_thresholds(Interval::range(0, 5), &[16, -4, 4, 0]),
        Interval::range(0, 16)
    );
    // The chain climbs each rung at most once and then stops.
    let mut acc = Interval::range(0, 0);
    for step in 0..12i128 {
        let next = acc.widen_thresholds(acc.join(Interval::range(0, step)), &ladder);
        if next == acc {
            break;
        }
        acc = next;
        assert!(
            step < 5,
            "threshold widening did not settle on a four-rung ladder"
        );
    }
}

#[test]
fn test_narrow_over_every_pair_stays_between_the_meet_and_self_and_is_idempotent() {
    // Two-sided: ⊑ self so a descending sequence descends, ⊒ self ⊓ new so it
    // never drops a value the true fixpoint keeps. Then idempotence — a second
    // application against the same `new` changes nothing, which is what bounds
    // the descending chain.
    for a in all_intervals() {
        for b in all_intervals() {
            let r = a.narrow(b);
            assert!(r.le(a), "narrow {a:?} △ {b:?} = {r:?} is not ⊑ self");
            assert!(
                a.meet(b).le(r),
                "narrow {a:?} △ {b:?} = {r:?} is below the meet {:?}",
                a.meet(b)
            );
            assert_eq!(r.narrow(b), r, "narrow is not idempotent at {a:?} △ {b:?}");
        }
    }
}

#[test]
fn test_narrow_recovers_an_infinite_endpoint_and_never_re_widens_a_finite_one() {
    // The asymmetry is the whole mechanism: an endpoint the widening pushed to
    // ∓∞ may come back, a finite one may not move outward — otherwise the
    // descending sequence has a step that ascends and never terminates.
    assert_eq!(
        Interval::range(0, POS_INF).narrow(Interval::range(0, 5)),
        Interval::range(0, 5)
    );
    assert_eq!(
        Interval::range(2, 5).narrow(Interval::range(0, 9)),
        Interval::range(2, 5)
    );
    assert_eq!(
        Interval::top().narrow(Interval::range(-3, 3)),
        Interval::range(-3, 3)
    );
    assert_eq!(
        Interval::range(0, POS_INF).narrow(Interval::empty()),
        Interval::empty()
    );
}
