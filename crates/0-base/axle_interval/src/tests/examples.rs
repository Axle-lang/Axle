//! Tests for the interval lattice and its transfer functions.

use axle_common::IntKind;

use crate::lattice::endpoint::{sat_mul, sat_neg};
use crate::*;

#[test]
fn test_and_mask_positive_bounds_to_zero_mask() {
    // slot = h & (cap-1), cap-1 = 15 → [0, 15].
    assert_eq!(Interval::top().and_mask(15), Interval::range(0, 15));
}

#[test]
fn test_and_mask_negative_is_top() {
    assert_eq!(Interval::top().and_mask(-1), Interval::top());
}

#[test]
fn test_fits_index_masked_slot_in_bounds() {
    // [0,15] indexes an array of length 16.
    assert!(Interval::range(0, 15).fits_index(16));
    // but not length 15.
    assert!(!Interval::range(0, 15).fits_index(15));
}

#[test]
fn test_rem_const_nonneg_dividend_is_zero_to_c_minus_one() {
    // (seed % 20000) with seed >= 0 → [0, 19999].
    assert_eq!(
        Interval::range(0, POS_INF).rem_const(20000),
        Interval::range(0, 19999)
    );
}

/// The window is exactly what the kind says, in both signednesses — the
/// bound every wrap-sensitive transfer is checked against.
#[test]
fn test_of_kind_is_the_type_window() {
    assert_eq!(Interval::of_kind(IntKind::I8), Interval::range(-128, 127));
    assert_eq!(Interval::of_kind(IntKind::U8), Interval::range(0, 255));
    assert_eq!(
        Interval::of_kind(IntKind::U64),
        Interval::range(0, u64::MAX as i128)
    );
}

/// A bound that fits survives; one that could wrap becomes ⊤. Both
/// directions, because keeping only the first would let an overflowing
/// bound through as if it were proven.
#[test]
fn test_fit_in_keeps_a_representable_bound_and_drops_a_wrapping_one() {
    let small = Interval::range(0, 100);
    assert_eq!(small.fit_in(IntKind::U8), small);
    assert_eq!(small.fit_in(IntKind::I32), small);
    assert_eq!(Interval::range(0, 300).fit_in(IntKind::U8), Interval::top());
    assert_eq!(Interval::range(-1, 10).fit_in(IntKind::U8), Interval::top());
    assert_eq!(
        Interval::range(0, u32::MAX as i128).fit_in(IntKind::I32),
        Interval::top()
    );
    // The pair that motivates an unsigned window at all: representable as
    // `u32`, not as `i32`.
    assert_eq!(
        Interval::range(0, u32::MAX as i128).fit_in(IntKind::U32),
        Interval::range(0, u32::MAX as i128)
    );
}

/// `fit_in` must not wrap the endpoints. Wrapping `[0, 300]` into `u8`
/// would read as `[0, 44]`, which excludes a reachable `100` — a bound
/// tighter than the truth is the one direction an interval may never take.
#[test]
fn test_fit_in_never_narrows_to_a_wrapped_window() {
    let over = Interval::range(0, 300).fit_in(IntKind::U8);
    assert_eq!(over, Interval::top());
    assert!(
        over.le(Interval::top()),
        "an over-wide bound must widen, never tighten"
    );
}

#[test]
fn test_rem_const_unsigned_unknown_dividend_is_symmetric() {
    assert_eq!(Interval::top().rem_const(1000), Interval::range(-999, 999));
}

#[test]
fn test_rem_variable_divisor_nonneg_dividend_stays_nonneg() {
    // seed % size64 with seed in [0, M) and size64 a runtime value ([0,+inf))
    // → [0, M): the fact that unlocks the LCG read loop.
    assert_eq!(
        Interval::range(0, 2147483646).rem_by(Interval::range(0, POS_INF)),
        Interval::range(0, 2147483646)
    );
}

#[test]
fn test_rem_variable_divisor_signed_dividend_is_top() {
    // A possibly-negative dividend by an unknown divisor keeps the guard.
    assert_eq!(Interval::top().rem_by(Interval::top()), Interval::top());
}

#[test]
fn test_rem_constant_divisor_defers_to_rem_const() {
    // A singleton divisor recovers the tighter [0, |c|-1] bound.
    assert_eq!(
        Interval::range(0, POS_INF).rem_by(Interval::constant(20000)),
        Interval::range(0, 19999)
    );
}

#[test]
fn test_excludes_zero_positive_divisor() {
    // d in [3, +inf) (euler7 d>=3) excludes 0 and -1.
    let d = Interval::range(3, POS_INF);
    assert!(d.excludes_zero());
    assert!(d.excludes_neg_one());
    assert!(d.is_positive());
}

#[test]
fn test_excludes_zero_false_when_range_spans_zero() {
    assert!(!Interval::range(-2, 2).excludes_zero());
}

#[test]
fn test_join_meet_le() {
    let a = Interval::range(0, 10);
    let b = Interval::range(5, 20);
    assert_eq!(a.join(b), Interval::range(0, 20));
    assert_eq!(a.meet(b), Interval::range(5, 10));
    assert!(a.le(Interval::range(0, 20)));
    assert!(!a.le(b));
}

#[test]
fn test_meet_disjoint_is_empty() {
    assert_eq!(
        Interval::range(0, 3).meet(Interval::range(5, 9)),
        Interval::Empty
    );
}

#[test]
fn test_widen_pushes_moving_endpoint_to_infinity() {
    // Loop counter climbing: [0,0] then [0,1] widens the hi to +inf.
    let old = Interval::range(0, 0);
    let grown = old.join(Interval::range(1, 1)); // [0,1]
    assert_eq!(old.widen(grown), Interval::range(0, POS_INF));
}

#[test]
fn test_widen_stable_endpoint_kept() {
    // lo stays 0, only hi moves → lo preserved.
    let w = Interval::range(0, 5).widen(Interval::range(0, 9));
    assert_eq!(w, Interval::range(0, POS_INF));
    // nothing moved → unchanged.
    assert_eq!(
        Interval::range(0, 5).widen(Interval::range(0, 5)),
        Interval::range(0, 5)
    );
}

#[test]
fn test_widen_thresholds_snaps_hi_to_modulus_landmark() {
    // [0,12345] grows toward [0, 2147483646]; with 2147483646 (an `% M`
    // landmark) in the ladder the hi snaps there instead of +inf, so the
    // modulo bound survives the fixpoint (the LCG win).
    let old = Interval::range(0, 12345);
    let grown = Interval::range(0, 2147483646);
    let w = old.widen_thresholds(grown, &[19999, 2147483646]);
    assert_eq!(w, Interval::range(0, 2147483646));
}

#[test]
fn test_widen_thresholds_no_covering_threshold_is_infinity() {
    // A hi beyond every threshold still widens to +inf (sound fallback).
    let w = Interval::range(0, 5).widen_thresholds(Interval::range(0, 9), &[7]);
    assert_eq!(w, Interval::range(0, POS_INF));
}

#[test]
fn test_widen_thresholds_empty_ladder_matches_plain_widen() {
    // No thresholds ⇒ identical to the plain ∓∞ widening.
    let old = Interval::range(0, 0);
    let new = Interval::range(0, 1);
    assert_eq!(old.widen_thresholds(new, &[]), old.widen(new),);
}

#[test]
fn test_add_saturates_at_infinity() {
    let x = Interval::range(0, POS_INF);
    let y = Interval::range(1, 1);
    assert_eq!(x.add(y), Interval::range(1, POS_INF));
}

#[test]
fn test_mul_endpoints() {
    // [2,3] * [4,5] = [8,15].
    assert_eq!(
        Interval::range(2, 3).mul(Interval::range(4, 5)),
        Interval::range(8, 15)
    );
    // sign flip: [-2,3] * [4,5] = [-10,15].
    assert_eq!(
        Interval::range(-2, 3).mul(Interval::range(4, 5)),
        Interval::range(-10, 15)
    );
}

#[test]
fn test_min_with_takes_the_lower_endpoints() {
    assert_eq!(
        Interval::range(0, 100).min_with(Interval::range(5, 9)),
        Interval::range(0, 9)
    );
}

#[test]
fn test_min_with_unbounded_side_is_capped_by_the_bounded_one() {
    // The clamp shape: an unknown value capped by a known upper bound.
    assert_eq!(
        Interval::top().min_with(Interval::constant(7)),
        Interval::range(NEG_INF, 7)
    );
    assert_eq!(
        Interval::range(0, POS_INF).min_with(Interval::constant(7)),
        Interval::range(0, 7)
    );
}

#[test]
fn test_max_with_takes_the_higher_endpoints() {
    assert_eq!(
        Interval::range(-4, 3).max_with(Interval::constant(0)),
        Interval::range(0, 3)
    );
    assert_eq!(
        Interval::top().max_with(Interval::constant(0)),
        Interval::range(0, POS_INF)
    );
}

#[test]
fn test_min_max_with_empty_operand_is_empty() {
    assert_eq!(
        Interval::empty().min_with(Interval::range(1, 2)),
        Interval::Empty
    );
    assert_eq!(
        Interval::range(1, 2).max_with(Interval::empty()),
        Interval::Empty
    );
}

#[test]
fn test_shl_const_is_power_of_two_mul() {
    assert_eq!(Interval::range(1, 3).shl_const(2), Interval::range(4, 12));
}

#[test]
fn test_empty_is_bottom_absorbing() {
    assert!(Interval::empty().is_empty());
    assert_eq!(
        Interval::empty().add(Interval::range(1, 2)),
        Interval::Empty
    );
    assert_eq!(
        Interval::empty().join(Interval::range(1, 2)),
        Interval::range(1, 2)
    );
}

// ─────────────────────────────────────────────────────────────────
// Corner cases: endpoint sentinels, ⊤/⊥ fallbacks, overflow branches.
// Each is a place a wrong result is a silent unsound bound.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_sub_endpoint_ordering() {
    // [a,b] - [c,d] = [a-d, b-c].
    assert_eq!(
        Interval::range(1, 5).sub(Interval::range(2, 3)),
        Interval::range(-2, 3)
    );
    assert_eq!(
        Interval::range(0, 0).sub(Interval::range(1, 1)),
        Interval::constant(-1)
    );
}

#[test]
fn test_neg_flips_and_reverses_endpoints() {
    assert_eq!(Interval::range(-2, 5).neg(), Interval::range(-5, 2));
    assert_eq!(Interval::constant(3).neg(), Interval::constant(-3));
    assert_eq!(Interval::empty().neg(), Interval::empty());
}

#[test]
fn test_sat_neg_maps_infinities_and_avoids_min_ub() {
    // The two sentinels swap; i128::MIN would overflow a plain negate, so
    // it must saturate, not panic/wrap.
    assert_eq!(sat_neg(NEG_INF), POS_INF);
    assert_eq!(sat_neg(POS_INF), NEG_INF);
    // NEG_INF *is* i128::MIN; sat_neg treats it as −∞ → +∞ (not the wrap).
    assert_eq!(sat_neg(i128::MIN), POS_INF);
    assert_eq!(sat_neg(5), -5);
}

#[test]
fn test_sat_mul_infinity_and_zero_rules() {
    assert_eq!(sat_mul(0, POS_INF), 0, "0·∞ = 0");
    assert_eq!(sat_mul(NEG_INF, 0), 0, "∞·0 = 0");
    assert_eq!(sat_mul(POS_INF, 2), POS_INF);
    assert_eq!(sat_mul(POS_INF, -2), NEG_INF, "+∞ · negative = −∞");
    assert_eq!(sat_mul(NEG_INF, -3), POS_INF, "−∞ · negative = +∞");
    assert_eq!(sat_mul(NEG_INF, POS_INF), NEG_INF, "signs differ → −∞");
    assert_eq!(sat_mul(3, 4), 12);
}

#[test]
fn test_add_indeterminate_infinity_is_saturated_not_wrapped() {
    // −∞ + +∞ is genuinely indeterminate; `sat_add` checks −∞ first, so it
    // resolves to −∞ (a sound over-approx: the whole line contains it).
    assert_eq!(sat_add(NEG_INF, POS_INF), NEG_INF);
    assert_eq!(sat_add(POS_INF, NEG_INF), NEG_INF);
}

#[test]
fn test_shl_const_overflow_branch() {
    // shift ≥ 127 exceeds i128 precision: only 0 stays 0, ⊥ stays ⊥,
    // everything else is conservatively ⊤.
    assert_eq!(Interval::constant(0).shl_const(200), Interval::constant(0));
    assert_eq!(Interval::empty().shl_const(200), Interval::empty());
    assert_eq!(Interval::range(1, 2).shl_const(200), Interval::top());
    // A normal shift is a multiply by 2^shift.
    assert_eq!(Interval::range(1, 3).shl_const(2), Interval::range(4, 12));
}

#[test]
fn test_rem_const_zero_divisor_is_top() {
    assert_eq!(Interval::range(0, 10).rem_const(0), Interval::top());
}

#[test]
fn test_nonneg_upto_negative_is_empty() {
    assert_eq!(Interval::nonneg_upto(-1), Interval::empty());
    assert_eq!(Interval::nonneg_upto(3), Interval::range(0, 3));
}

// ─────────────────────────────────────────────────────────────────
// Deterministic grid property tests. The domain is enumerated
// exhaustively over a small endpoint ladder (incl. ∓∞); soundness is
// checked against every concrete member in a window. A bug in any
// transfer or in the lattice order surfaces as a failing
// (interval, concrete) pair rather than a hand-picked example passing.
// ─────────────────────────────────────────────────────────────────

/// Endpoint ladder: small finite values plus the two sentinels.
const LADDER: [i128; 9] = [NEG_INF, -3, -2, -1, 0, 1, 2, 3, POS_INF];

/// Every representable interval over [`LADDER`] — `Empty` plus each
/// `lo <= hi` pair.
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

/// The concrete integers in `iv`, clamped to a window so an unbounded
/// endpoint still yields test points near the boundary. Sufficient to
/// catch unsoundness: a too-narrow *finite* result is produced only by
/// *finite* inputs, which the window enumerates fully.
fn concrete_members(iv: Interval) -> Vec<i128> {
    match iv {
        Interval::Empty => vec![],
        Interval::Range { lo, hi } => {
            let lo_c = lo.max(-8);
            let hi_c = hi.min(8);
            (lo_c..=hi_c).collect()
        }
    }
}

/// `z ∈ iv`.
fn contains(iv: Interval, z: i128) -> bool {
    match iv {
        Interval::Empty => false,
        Interval::Range { lo, hi } => lo <= z && z <= hi,
    }
}

/// Soundness of a binary transfer: every concrete result lands in the
/// abstract result. `conc` returns `None` where the concrete op is
/// undefined (e.g. `% 0`).
fn assert_sound_binary(
    name: &str,
    abs: impl Fn(Interval, Interval) -> Interval,
    conc: impl Fn(i128, i128) -> Option<i128>,
) {
    for a in all_intervals() {
        for b in all_intervals() {
            let r = abs(a, b);
            for x in concrete_members(a) {
                for y in concrete_members(b) {
                    if let Some(z) = conc(x, y) {
                        assert!(
                            contains(r, z),
                            "{name}: {a:?} ⊙ {b:?} = {r:?} must contain {x}⊙{y}={z}"
                        );
                    }
                }
            }
        }
    }
}

/// Monotonicity of a binary transfer in both arguments: `a ⊑ a' ⇒
/// f(a,b) ⊑ f(a',b)` and symmetrically.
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
                    "{name} not monotone in arg1: {a:?}⊑{a2:?} but f(a,b)={:?} ⋢ f(a',b)={:?}",
                    f(a, b),
                    f(a2, b)
                );
                assert!(f(b, a).le(f(b, a2)), "{name} not monotone in arg2");
            }
        }
    }
}

#[test]
fn prop_add_sub_mul_are_sound() {
    assert_sound_binary("add", |a, b| a.add(b), |x, y| Some(x + y));
    assert_sound_binary("sub", |a, b| a.sub(b), |x, y| Some(x - y));
    assert_sound_binary("mul", |a, b| a.mul(b), |x, y| Some(x * y));
}

#[test]
fn prop_neg_is_sound() {
    for a in all_intervals() {
        let r = a.neg();
        for x in concrete_members(a) {
            assert!(contains(r, -x), "neg {a:?}={r:?} must contain -{x}");
        }
    }
}

#[test]
fn prop_rem_and_shl_are_sound() {
    // rem_const over each finite constant in the ladder.
    for &c in &[-3i128, -2, -1, 1, 2, 3] {
        assert_sound_binary(
            "rem_const",
            move |a, _| a.rem_const(c),
            move |x, _| Some(x % c),
        );
    }
    assert_sound_binary(
        "rem_by",
        |a, b| a.rem_by(b),
        |x, y| if y == 0 { None } else { Some(x % y) },
    );
    // and_mask over each finite non-negative mask.
    for &m in &[0i128, 1, 2, 3] {
        assert_sound_binary(
            "and_mask",
            move |a, _| a.and_mask(m),
            move |x, _| Some(x & m),
        );
    }
    for shift in 0u32..4 {
        for a in all_intervals() {
            let r = a.shl_const(shift);
            for x in concrete_members(a) {
                assert!(
                    contains(r, x << shift),
                    "shl {a:?}<<{shift} must contain {}",
                    x << shift
                );
            }
        }
    }
}

#[test]
fn prop_lattice_ops_are_sound_and_monotone() {
    // join over-approximates both operands; meet under-approximates.
    for a in all_intervals() {
        for b in all_intervals() {
            let j = a.join(b);
            assert!(a.le(j) && b.le(j), "join {a:?}⊔{b:?}={j:?} must be ≥ both");
            let m = a.meet(b);
            assert!(m.le(a) && m.le(b), "meet {a:?}⊓{b:?}={m:?} must be ≤ both");
        }
    }
    assert_monotone_binary("join", |a, b| a.join(b));
    assert_monotone_binary("meet", |a, b| a.meet(b));
    assert_monotone_binary("add", |a, b| a.add(b));
    assert_monotone_binary("mul", |a, b| a.mul(b));
}

#[test]
fn prop_widen_is_upper_bound_and_terminates() {
    // widen(a, b) ⊒ a ⊔ b for every pair (sound over-approximation).
    for a in all_intervals() {
        for b in all_intervals() {
            assert!(
                a.join(b).le(a.widen(b)),
                "widen {a:?}▽{b:?}={:?} must be ≥ join {:?}",
                a.widen(b),
                a.join(b)
            );
        }
    }
    // Ascending chain: from any start, feeding an ever-growing range must
    // stabilise (endpoints jump to ∓∞) in a bounded number of steps — the
    // termination guarantee a loop fixpoint rides.
    for &start in &all_intervals() {
        let mut acc = start;
        let mut steps = 0;
        loop {
            let next = acc.widen(acc.join(Interval::range(-(steps as i128), steps as i128)));
            if next == acc {
                break;
            }
            acc = next;
            steps += 1;
            assert!(
                steps <= 4,
                "widen chain from {start:?} did not stabilise in ≤4 steps"
            );
        }
    }
}

// ─────────────────────────────────────────────────────────────────
// Narrowing + branch-narrowing + the div / shr / bit transfers.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_narrow_recovers_infinity_keeps_finite() {
    // Widening pushed hi to +∞; re-evaluation says [0,5], so hi narrows back
    // to 5 while the finite lo 0 is preserved.
    assert_eq!(
        Interval::range(0, POS_INF).narrow(Interval::range(0, 5)),
        Interval::range(0, 5)
    );
    // A finite endpoint is never re-widened by narrowing, even when `new`
    // is looser there.
    assert_eq!(
        Interval::range(2, 5).narrow(Interval::range(0, 9)),
        Interval::range(2, 5)
    );
}

#[test]
fn test_narrow_comparisons_carve_the_edge() {
    assert_eq!(
        Interval::range(0, 10).narrow_lt(Interval::constant(5)),
        Interval::range(0, 4)
    );
    assert_eq!(
        Interval::range(0, 10).narrow_le(Interval::constant(5)),
        Interval::range(0, 5)
    );
    assert_eq!(
        Interval::range(0, 10).narrow_gt(Interval::constant(3)),
        Interval::range(4, 10)
    );
    assert_eq!(
        Interval::range(0, 10).narrow_ge(Interval::constant(3)),
        Interval::range(3, 10)
    );
    assert_eq!(
        Interval::range(0, 10).narrow_eq(Interval::range(3, 6)),
        Interval::range(3, 6)
    );
}

#[test]
fn test_narrow_ne_only_peels_singleton_endpoint() {
    // A singleton on the low end is peeled off.
    assert_eq!(
        Interval::range(3, 10).narrow_ne(Interval::constant(3)),
        Interval::range(4, 10)
    );
    // An interior singleton is inexpressible as a hole → unchanged.
    assert_eq!(
        Interval::range(0, 10).narrow_ne(Interval::constant(5)),
        Interval::range(0, 10)
    );
    // A non-singleton bound never tightens.
    assert_eq!(
        Interval::range(0, 10).narrow_ne(Interval::range(2, 4)),
        Interval::range(0, 10)
    );
}

#[test]
fn test_div_sign_and_magnitude() {
    // nonneg / positive → nonneg, bounded by the dividend magnitude.
    assert_eq!(
        Interval::range(0, 3).div(Interval::constant(1)),
        Interval::range(0, 3)
    );
    // nonneg / negative → nonpos.
    assert_eq!(
        Interval::range(0, 4).div(Interval::range(-2, -1)),
        Interval::range(-4, 0)
    );
    // divisor straddles zero → both signs, bounded by magnitude.
    assert_eq!(
        Interval::range(-3, 3).div(Interval::range(-2, 2)),
        Interval::range(-3, 3)
    );
}

/// The corner-exact path, and the reason it exists: bounding the quotient by
/// the dividend's magnitude answers `[0, 200]` where the truth is `[25, 50]`
/// — a bound 4× too loose here, and 400000× too loose for a divisor that
/// size.
#[test]
fn test_div_constant_divisor_divides_the_endpoints() {
    assert_eq!(
        Interval::range(100, 200).div(Interval::constant(4)),
        Interval::range(25, 50)
    );
    assert_eq!(
        Interval::range(0, 159_999_200_001).div(Interval::constant(400_000)),
        Interval::range(0, 399_998)
    );
}

/// Truncation is toward zero, so a negative dividend's quotient is the
/// *larger* endpoint — the case a floor-division reading gets wrong by one.
#[test]
fn test_div_truncates_toward_zero_on_a_negative_dividend() {
    // -7 / 2 == -3 (trunc), not -4 (floor).
    assert_eq!(
        Interval::range(-7, -1).div(Interval::constant(2)),
        Interval::range(-3, 0)
    );
}

/// A divisor interval that keeps its sign is still exact: the extremes sit
/// on corners, so the widest quotient comes from the smallest divisor.
#[test]
fn test_div_ranged_divisor_keeps_the_corner_bound() {
    assert_eq!(
        Interval::range(100, 200).div(Interval::range(2, 4)),
        Interval::range(25, 100)
    );
}

/// A divisor that merely *touches* zero keeps its sign: dividing by zero
/// traps, so the surviving values all divided by something in `[1, 4]`. The
/// alternative — treating the `0` as a value the quotient must cover — widens
/// to `[-200, 200]` and loses the non-negativity every `x / n` with an
/// unproven-positive `n` depends on.
#[test]
fn test_div_divisor_touching_zero_peels_the_trap() {
    assert_eq!(
        Interval::range(100, 200).div(Interval::range(0, 4)),
        Interval::range(25, 200)
    );
    // Every division traps ⇒ no value at all.
    assert_eq!(
        Interval::range(100, 200).div(Interval::constant(0)),
        Interval::empty()
    );
}

/// A divisor **straddling** zero is the case the peel cannot help: the
/// remaining set is two pieces, so the sign is genuinely undetermined and the
/// magnitude bound is the answer.
#[test]
fn test_div_divisor_straddling_zero_falls_back_to_magnitude() {
    assert_eq!(
        Interval::range(100, 200).div(Interval::range(-4, 4)),
        Interval::range(-200, 200)
    );
}

/// An infinite endpoint has no corner to divide, and falls back the same way.
#[test]
fn test_div_infinite_endpoint_falls_back_to_magnitude() {
    assert_eq!(
        Interval::range(0, POS_INF).div(Interval::constant(4)),
        Interval::range(0, POS_INF)
    );
}

/// `INT_MIN / -1` is the overflow every signed division carries. In i128
/// endpoint arithmetic it is representable, so the transfer answers with the
/// mathematical value and no negate overflows.
#[test]
fn test_div_int_min_over_minus_one_does_not_overflow() {
    let int_min = i64::MIN as i128;
    assert_eq!(
        Interval::constant(int_min).div(Interval::constant(-1)),
        Interval::constant(-int_min)
    );
}

/// ⊥ divides to ⊥ on either side — the vacuous answer must not become a
/// bound (the trap `nonneg_facts` refuses).
#[test]
fn test_div_empty_operand_stays_empty() {
    assert_eq!(
        Interval::empty().div(Interval::constant(4)),
        Interval::empty()
    );
    assert_eq!(
        Interval::range(1, 9).div(Interval::empty()),
        Interval::empty()
    );
}

#[test]
fn test_shr_is_floor_division() {
    assert_eq!(Interval::range(8, 16).shr(1), Interval::range(4, 8));
    // Arithmetic shift floors toward −∞: -1 >> 1 == -1, not 0.
    assert_eq!(Interval::range(-8, -1).shr(1), Interval::range(-4, -1));
    assert_eq!(Interval::empty().shr(3), Interval::empty());
}

/// The AND bound needs no literal: a non-negative *operand* bounds the
/// result whatever the other operand is, which is the fact the
/// literal-mask test was standing in for.
#[test]
fn test_bitand_is_bounded_by_the_smaller_nonneg_operand() {
    assert_eq!(
        Interval::range(0, 100).bitand(Interval::range(0, 7)),
        Interval::range(0, 7)
    );
    // The other operand may be unknown, negative, unbounded: masking by a
    // non-negative value still clears every bit above it.
    assert_eq!(
        Interval::top().bitand(Interval::range(0, 63)),
        Interval::range(0, 63)
    );
    // Neither operand provably non-negative ⇒ the two's-complement AND spans ⊤.
    assert_eq!(Interval::top().bitand(Interval::top()), Interval::top());
}

/// `and_mask` is that transfer with a singleton operand, not a second
/// derivation of the same bound.
#[test]
fn test_and_mask_agrees_with_bitand_of_a_singleton() {
    for m in [0i128, 7, 1023] {
        assert_eq!(
            Interval::top().and_mask(m),
            Interval::top().bitand(Interval::constant(m)),
            "and_mask({m}) must be bitand(constant({m}))"
        );
    }
}

/// A range of shift counts is a multiplication by the range of powers, so
/// the widest result comes from the largest count and the narrowest from the
/// smallest — no endpoint arithmetic in the caller.
#[test]
fn test_shl_by_a_range_of_counts_spans_the_powers() {
    assert_eq!(
        Interval::range(1, 2).shl_by(Interval::range(1, 3)),
        Interval::range(2, 16)
    );
    assert_eq!(
        Interval::range(1, 2).shl_by(Interval::constant(2)),
        Interval::range(1, 2).shl_const(2)
    );
}

/// An overflowing shift saturates to `+∞` rather than losing the high bits.
/// A hand-written i64 version has to detect the loss and degrade; here the
/// saturating endpoint arithmetic makes the hazard structurally absent.
#[test]
fn test_shl_by_overflow_saturates_instead_of_truncating() {
    let huge = Interval::constant(1i128 << 120);
    match huge.shl_by(Interval::constant(20)) {
        Interval::Range { hi, .. } => assert_eq!(hi, POS_INF),
        Interval::Empty => panic!("a shifted singleton is not empty"),
    }
}

/// `v >> k` is monotone in `k`, so the extremes over a count range sit at
/// its endpoints.
#[test]
fn test_shr_by_a_range_of_counts_joins_the_endpoint_shifts() {
    assert_eq!(
        Interval::range(64, 256).shr_by(Interval::range(1, 3)),
        Interval::range(8, 128)
    );
}

/// The logical shift is only the arithmetic one above zero, so an operand
/// that may be negative answers ⊤ — and ⊥ is refused rather than answered
/// vacuously, since `is_nonneg` holds for it.
#[test]
fn test_ushr_by_refuses_a_possibly_negative_or_empty_operand() {
    assert_eq!(
        Interval::range(-1, 256).ushr_by(Interval::constant(1)),
        Interval::top()
    );
    // ⊥ in, ⊥ out: an unreachable point yields no value, and answering ⊤
    // there would let a contradiction pass for an unbounded value.
    assert_eq!(
        Interval::empty().ushr_by(Interval::constant(1)),
        Interval::empty()
    );
    assert_eq!(
        Interval::range(64, 256).ushr_by(Interval::constant(2)),
        Interval::range(16, 64)
    );
}

#[test]
fn test_bitor_mask_bounds_and_sign() {
    // [0,3] | 4 sets bit 2 on every value → [4, 7].
    assert_eq!(Interval::range(0, 3).bitor_mask(4), Interval::range(4, 7));
    // A sign bit spans ⊤.
    assert_eq!(Interval::range(-1, 3).bitor_mask(4), Interval::top());
}

#[test]
fn test_bitxor_nonneg_bit_span() {
    assert_eq!(
        Interval::range(0, 3).bitxor(Interval::range(0, 3)),
        Interval::range(0, 3)
    );
    // A sign bit spans ⊤.
    assert_eq!(
        Interval::range(-1, 1).bitxor(Interval::constant(1)),
        Interval::top()
    );
}

#[test]
fn test_excludes_neg_one_is_strict_at_both_edges_of_the_minus_one() {
    assert!(Interval::range(0, 5).excludes_neg_one());
    assert!(Interval::range(-3, -2).excludes_neg_one());
    assert!(!Interval::range(-1, 5).excludes_neg_one());
    assert!(!Interval::range(-2, -1).excludes_neg_one());
    assert!(!Interval::constant(-1).excludes_neg_one());
    assert!(Interval::empty().excludes_neg_one());
}

#[test]
fn test_excludes_zero_is_strict_at_the_zero_endpoint() {
    assert!(!Interval::range(0, 3).excludes_zero());
    assert!(!Interval::range(-1, 0).excludes_zero());
    assert!(!Interval::constant(0).excludes_zero());
    assert!(Interval::range(1, 3).excludes_zero());
    assert!(Interval::range(-3, -1).excludes_zero());
}

#[test]
fn test_proves_nonneg_refuses_bottom_while_is_nonneg_accepts_it() {
    // ⊥ is vacuously non-negative as a lattice reading; a rule that raises a floor
    // on it must not fire.
    assert!(Interval::empty().is_nonneg());
    assert!(!Interval::empty().proves_nonneg());
    assert!(Interval::constant(0).proves_nonneg());
    assert!(!Interval::range(-1, 0).proves_nonneg());
}

#[test]
fn test_is_positive_needs_a_floor_of_one() {
    assert!(Interval::empty().is_positive());
    assert!(Interval::range(1, 5).is_positive());
    assert!(!Interval::range(0, 5).is_positive());
}

#[test]
fn test_shl_by_a_count_of_the_width_is_unbounded_and_one_below_is_exact() {
    // `1 << 127` is i128::MIN, so the count range must stop at 126.
    assert_eq!(
        Interval::constant(1).shl_by(Interval::constant(127)),
        Interval::top()
    );
    assert_eq!(
        Interval::constant(1).shl_by(Interval::constant(126)),
        Interval::constant(1i128 << 126)
    );
}

#[test]
fn test_shr_by_a_count_of_the_width_is_unbounded() {
    assert_eq!(
        Interval::constant(5).shr_by(Interval::constant(127)),
        Interval::top()
    );
    assert_eq!(
        Interval::constant(5).shr_by(Interval::constant(126)),
        Interval::constant(0)
    );
}

#[test]
fn test_shl_const_of_exactly_the_width_is_unbounded_and_one_below_is_exact() {
    assert_eq!(Interval::constant(1).shl_const(127), Interval::top());
    assert_eq!(
        Interval::constant(1).shl_const(126),
        Interval::constant(1i128 << 126)
    );
}

#[test]
fn test_bitor_cover_is_the_all_ones_mask_over_the_top_bit_of_the_larger_operand() {
    // Every value in [0, 5] OR'd with 0 stays under 8: the cover is 0b111.
    assert_eq!(
        Interval::range(0, 5).bitor(Interval::constant(0)),
        Interval::range(0, 7)
    );
}

#[test]
fn test_bitor_cover_just_below_the_top_bit_is_the_all_ones_mask() {
    // 2^125 has its top bit at 125, so the cover is the 126-bit all-ones mask.
    assert_eq!(
        Interval::constant(1i128 << 125).bitor(Interval::constant(0)),
        Interval::range(1i128 << 125, (1i128 << 126) - 1)
    );
}

#[test]
fn test_bitwise_cover_goes_unbounded_once_the_top_bit_is_reached() {
    // 2^126 needs bit 126 in its cover, which no finite i128 mask provides.
    let top_bit = Interval::constant(1i128 << 126);
    assert_eq!(
        top_bit.bitor(Interval::constant(0)),
        Interval::range(1i128 << 126, POS_INF)
    );
    assert_eq!(
        top_bit.bitxor(Interval::constant(0)),
        Interval::range(0, POS_INF)
    );
}

#[test]
fn test_fits_index_rejects_the_length_itself_and_admits_the_last_slot() {
    assert!(Interval::range(0, 3).fits_index(4));
    assert!(!Interval::range(0, 4).fits_index(4));
    assert!(!Interval::range(-1, 2).fits_index(5));
    assert!(Interval::empty().fits_index(0));
}

#[test]
fn test_range_normalises_a_crossed_pair_to_bottom_and_keeps_a_point() {
    assert_eq!(Interval::range(3, 2), Interval::empty());
    assert_eq!(Interval::range(2, 2), Interval::constant(2));
}

#[test]
fn test_widen_thresholds_with_a_bottom_side_returns_the_other_side() {
    let ladder = [0i128, 10];
    assert_eq!(
        Interval::empty().widen_thresholds(Interval::range(1, 2), &ladder),
        Interval::range(1, 2)
    );
    assert_eq!(
        Interval::range(1, 2).widen_thresholds(Interval::empty(), &ladder),
        Interval::range(1, 2)
    );
}

#[test]
fn test_rem_by_a_zero_constant_does_not_route_to_the_constant_remainder() {
    // A zero divisor traps and bounds nothing here; the dividend bound is the answer.
    assert_eq!(
        Interval::range(0, 7).rem_by(Interval::constant(0)),
        Interval::range(0, 7)
    );
}

#[test]
fn test_shift_count_beyond_the_width_is_reduced_modulo_the_width() {
    // Reddens when a count is used raw: `127i8 >> 9` is `127 >> 1 = 63` under the
    // modular rule, and the raw count 9 answers `0`, which excludes it.
    let value = Interval::constant(127);
    let count = Interval::constant(9).shift_count_in(IntKind::I8);
    assert_eq!(count, Interval::constant(1));
    let shifted = value.shr_by(count);
    assert!(shifted.le(Interval::constant(63)) && Interval::constant(63).le(shifted));
    let unsigned = value.ushr_by(count);
    assert_eq!(unsigned, Interval::constant(63));
}

#[test]
fn test_shift_count_range_that_wraps_or_is_unbounded_covers_every_count() {
    let every = Interval::range(0, 7);
    assert_eq!(Interval::range(7, 9).shift_count_in(IntKind::I8), every);
    assert_eq!(Interval::range(0, 100).shift_count_in(IntKind::I8), every);
    assert_eq!(Interval::range(-1, 0).shift_count_in(IntKind::I8), every);
    assert_eq!(
        Interval::range(0, POS_INF).shift_count_in(IntKind::I8),
        every
    );
    assert_eq!(
        Interval::range(NEG_INF, 0).shift_count_in(IntKind::U8),
        every
    );
    assert_eq!(
        Interval::range(10, 12).shift_count_in(IntKind::U8),
        Interval::range(2, 4)
    );
    assert_eq!(
        Interval::empty().shift_count_in(IntKind::I8),
        Interval::empty()
    );
}

/// Soundness of a branch-narrowing: it never widens `self`, and it drops no
/// concrete `x ∈ self` that satisfies `rel(x, y)` for some `y ∈ bound`.
fn assert_narrow_sound(
    name: &str,
    narrow: impl Fn(Interval, Interval) -> Interval,
    rel: impl Fn(i128, i128) -> bool,
) {
    for s in all_intervals() {
        for b in all_intervals() {
            let r = narrow(s, b);
            assert!(r.le(s), "{name}: {s:?} ▷ {b:?} = {r:?} must be ⊑ self");
            let ys = concrete_members(b);
            for x in concrete_members(s) {
                if ys.iter().any(|&y| rel(x, y)) {
                    assert!(
                        contains(r, x),
                        "{name}: {s:?} ▷ {b:?} = {r:?} dropped {x} (has a witness in {b:?})"
                    );
                }
            }
        }
    }
}

#[test]
fn prop_branch_narrowings_are_sound() {
    assert_narrow_sound("narrow_lt", |s, b| s.narrow_lt(b), |x, y| x < y);
    assert_narrow_sound("narrow_le", |s, b| s.narrow_le(b), |x, y| x <= y);
    assert_narrow_sound("narrow_gt", |s, b| s.narrow_gt(b), |x, y| x > y);
    assert_narrow_sound("narrow_ge", |s, b| s.narrow_ge(b), |x, y| x >= y);
    assert_narrow_sound("narrow_eq", |s, b| s.narrow_eq(b), |x, y| x == y);
    assert_narrow_sound("narrow_ne", |s, b| s.narrow_ne(b), |x, y| x != y);
}

#[test]
fn prop_narrow_recovers_within_bounds() {
    // narrow(a, b) stays ⊒ a ⊓ b (sound) and ⊑ a (never widens) for every
    // pair — the two-sided contract that makes a descending sequence safe.
    for a in all_intervals() {
        for b in all_intervals() {
            let r = a.narrow(b);
            assert!(r.le(a), "narrow {a:?}△{b:?}={r:?} must be ⊑ self");
            assert!(
                a.meet(b).le(r),
                "narrow {a:?}△{b:?}={r:?} must be ⊒ meet {:?}",
                a.meet(b)
            );
        }
    }
}

#[test]
fn prop_div_shr_are_sound() {
    assert_sound_binary(
        "div",
        |a, b| a.div(b),
        |x, y| if y == 0 { None } else { Some(x / y) },
    );
    for shift in 0u32..4 {
        for a in all_intervals() {
            let r = a.shr(shift);
            for x in concrete_members(a) {
                assert!(
                    contains(r, x >> shift),
                    "shr {a:?}>>{shift} must contain {}",
                    x >> shift
                );
            }
        }
    }
}

#[test]
fn prop_bitor_bitxor_are_sound() {
    for &m in &[0i128, 1, 2, 3] {
        assert_sound_binary(
            "bitor_mask",
            move |a, _| a.bitor_mask(m),
            move |x, _| Some(x | m),
        );
    }
    assert_sound_binary("bitxor", |a, b| a.bitxor(b), |x, y| Some(x ^ y));
}
