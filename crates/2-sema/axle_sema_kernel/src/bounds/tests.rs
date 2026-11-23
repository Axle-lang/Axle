//! Unit + exhaustive-oracle tests for the bound obligation.
//!
//! The oracle is the definition itself: enumerate every small valuation of the
//! tracked keys, keep the ones the stores actually permit, and check that
//! whenever [`discharge`] says *proven* the access really is in bounds on all of
//! them. Soundness is the property under test — completeness is deliberately not
//! claimed (the hop cap and the per-term decomposition both lose precision), so
//! the reverse direction is asserted only on the named cases that motivate the
//! composition.

use super::*;
use crate::relational;
use crate::relational::{DiffKey, MaxBound};

/// Set `hi − lo ≤ c` on a difference store.
fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
    dbc.set(DiffKey::new(hi, lo), MaxBound { limit: c });
}

/// Bind `key ∈ [lo, hi]` in an interval store.
fn ivl(m: &mut Intervals, key: u32, lo: i128, hi: i128) {
    m.insert(key, Interval::range(lo, hi));
}

const HOPS: u32 = 4;

// ─────────────────────────────────────────────────────────────────
// The composition — an obligation neither store proves alone.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_discharge_composes_an_interval_lower_half_with_a_relational_upper_half() {
    // `i < len` is relational; `i >= 0` is a plain per-value fact. Neither store
    // holds both, and this is the shape every hot loop over a container has.
    let mut diffs = Dbc::new();
    edge(&mut diffs, /*i*/ 1, /*len*/ 2, -1); // i − len ≤ −1
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, POS_INF); // i ≥ 0
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    assert!(discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &diffs
        },
        HOPS
    ));
}

#[test]
fn test_discharge_refuses_the_same_access_without_the_lower_half() {
    // Drop only the non-negativity: `i < len` alone is not a safe access, and a
    // domain that answered `true` here would elide a check on a negative index.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, 2, -1);
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    assert!(!discharge(
        &o,
        Stores {
            intervals: &Intervals::new(),
            diffs: &diffs
        },
        HOPS
    ));
}

#[test]
fn test_discharge_composes_a_relational_lower_half_with_an_interval_upper_half() {
    // The mirror: the index is bounded above only by a constant interval, and
    // its non-negativity comes from a dominating guard recorded as an edge
    // (κ0 − i ≤ 0). The length is a term whose interval floor is what closes it.
    let mut diffs = Dbc::new();
    edge(&mut diffs, SENTINEL_KEY, 1, 0); // 0 − i ≤ 0  ⟹  i ≥ 0
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, NEG_INF, 7); // i ≤ 7
    ivl(&mut intervals, 2, 8, POS_INF); // len ≥ 8
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    assert!(discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &diffs
        },
        HOPS
    ));
}

#[test]
fn test_discharge_refuses_when_the_interval_floor_is_one_short() {
    // `i ≤ 7` against `len ≥ 7` leaves `i == 7 == len` possible — off by exactly
    // one, the error a `<=` / `<` slip makes and the only one that matters here.
    let mut diffs = Dbc::new();
    edge(&mut diffs, SENTINEL_KEY, 1, 0);
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, NEG_INF, 7);
    ivl(&mut intervals, 2, 7, POS_INF);
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    assert!(!discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &diffs
        },
        HOPS
    ));
}

// ─────────────────────────────────────────────────────────────────
// A constant bound is the same difference taken against κ0.
// ─────────────────────────────────────────────────────────────────

/// Reddens if an unproven (`POS_INF`) index bound is compared against a limit
/// that saturated to `POS_INF`: the upper half would read as proven.
#[test]
fn test_upper_half_is_unproven_when_the_limit_saturates_to_the_unproven_sentinel() {
    let o = Obligation {
        index: Index::offset(1, i128::MIN),
        bound: Bound::Key(2),
    };
    let stores = Stores {
        intervals: &Intervals::new(),
        diffs: &Dbc::new(),
    };
    assert!(!verdict(&o, stores, HOPS).upper);
}

#[test]
fn test_discharge_constant_bound_from_an_interval_alone() {
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, 15);
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Const(16),
    };
    assert!(discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &Dbc::new()
        },
        HOPS
    ));
}

#[test]
fn test_discharge_constant_bound_refuses_the_last_index_plus_one() {
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, 16);
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Const(16),
    };
    assert!(!discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &Dbc::new()
        },
        HOPS
    ));
}

#[test]
fn test_discharge_constant_bound_from_a_relational_edge_against_kappa_zero() {
    // No interval at all: `i ≤ 15` and `i ≥ 0` stated as two edges against κ0.
    // A constant length must be dischargeable without the interval store, since
    // the relational tier is the one that will call this on a stamped `Const`.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, SENTINEL_KEY, 15); // i − 0 ≤ 15
    edge(&mut diffs, SENTINEL_KEY, 1, 0); //  0 − i ≤ 0
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Const(16),
    };
    assert!(discharge(
        &o,
        Stores {
            intervals: &Intervals::new(),
            diffs: &diffs
        },
        HOPS
    ));
}

// ─────────────────────────────────────────────────────────────────
// The constant displacement.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_discharge_offset_index_needs_the_room_for_the_offset() {
    // `arr[i + 1]` under `i < len` is NOT in bounds; under `i < len − 1` it is.
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, POS_INF);
    let o = Obligation {
        index: Index::offset(1, 1),
        bound: Bound::Key(2),
    };

    let mut tight = Dbc::new();
    edge(&mut tight, 1, 2, -1); // i − len ≤ −1
    assert!(!discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &tight
        },
        HOPS
    ));

    let mut room = Dbc::new();
    edge(&mut room, 1, 2, -2); // i − len ≤ −2
    assert!(discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &room
        },
        HOPS
    ));
}

#[test]
fn test_discharge_negative_offset_needs_the_lower_half_to_absorb_it() {
    // `arr[i − 1]` under `i ≥ 0` is out of bounds at `i == 0`; under `i ≥ 1` it
    // is fine. The lower half is where the displacement bites.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, 2, -1);
    let o = Obligation {
        index: Index::offset(1, -1),
        bound: Bound::Key(2),
    };

    let mut from_zero = Intervals::new();
    ivl(&mut from_zero, 1, 0, POS_INF);
    assert!(!discharge(
        &o,
        Stores {
            intervals: &from_zero,
            diffs: &diffs
        },
        HOPS
    ));

    let mut from_one = Intervals::new();
    ivl(&mut from_one, 1, 1, POS_INF);
    assert!(discharge(
        &o,
        Stores {
            intervals: &from_one,
            diffs: &diffs
        },
        HOPS
    ));
}

// ─────────────────────────────────────────────────────────────────
// The three-term index — a sum the domain cannot store but can answer.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_discharge_shifted_index_cancels_the_shift_through_kappa_zero() {
    // `row[base + k]` where `k < row.length − base`: the split that works is
    // (base − κ0) + (k − len), and neither addend alone relates to `len`.
    // Keys: base=1, k=3, len=2.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, SENTINEL_KEY, 4); // base ≤ 4
    edge(&mut diffs, 3, 2, -5); // k − len ≤ −5
    edge(&mut diffs, SENTINEL_KEY, 1, 0); // base ≥ 0
    edge(&mut diffs, SENTINEL_KEY, 3, 0); // k ≥ 0
    let o = Obligation {
        index: Index {
            base: 1,
            shift: Some(3),
            off: 0,
        },
        bound: Bound::Key(2),
    };
    assert!(discharge(
        &o,
        Stores {
            intervals: &Intervals::new(),
            diffs: &diffs
        },
        HOPS
    ));
}

#[test]
fn test_discharge_shifted_index_refuses_when_neither_split_closes() {
    // Same shape, one unit short: base ≤ 4 and k − len ≤ −4 leaves
    // base + k == len possible.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, SENTINEL_KEY, 4);
    edge(&mut diffs, 3, 2, -4);
    edge(&mut diffs, SENTINEL_KEY, 1, 0);
    edge(&mut diffs, SENTINEL_KEY, 3, 0);
    let o = Obligation {
        index: Index {
            base: 1,
            shift: Some(3),
            off: 0,
        },
        bound: Bound::Key(2),
    };
    assert!(!discharge(
        &o,
        Stores {
            intervals: &Intervals::new(),
            diffs: &diffs
        },
        HOPS
    ));
}

#[test]
fn test_discharge_shifted_index_lower_half_needs_both_addends() {
    // A non-negative base with an unbounded-below shift proves nothing: the sum
    // can still be negative. Each addend must carry its own floor.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, 2, -9); // base ≤ len − 9
    edge(&mut diffs, 3, 2, -9); // shift ≤ len − 9
                                // Both addends are ceilinged, so the upper half closes either way and the
                                // test turns purely on the floors.
    let mut only_base = Intervals::new();
    ivl(&mut only_base, 1, 0, 3);
    ivl(&mut only_base, 3, NEG_INF, 3);
    let o = Obligation {
        index: Index {
            base: 1,
            shift: Some(3),
            off: 0,
        },
        bound: Bound::Key(2),
    };
    assert!(!discharge(
        &o,
        Stores {
            intervals: &only_base,
            diffs: &diffs
        },
        HOPS
    ));

    let mut both = only_base.clone();
    ivl(&mut both, 3, 0, 3);
    assert!(discharge(
        &o,
        Stores {
            intervals: &both,
            diffs: &diffs
        },
        HOPS
    ));
}

// ─────────────────────────────────────────────────────────────────
// diff_ub — the shared primitive.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_diff_ub_takes_the_tighter_of_the_two_stores() {
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, 2, 5);
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, 3);
    ivl(&mut intervals, 2, 1, 9);
    let s = Stores {
        intervals: &intervals,
        diffs: &diffs,
    };
    // relational says ≤ 5, intervals say 3 − 1 = 2 — the tighter one wins.
    assert_eq!(diff_ub(s, 1, 2, HOPS), 2);
    // …and the other way round when the relational edge is the tighter.
    let mut tight = Dbc::new();
    edge(&mut tight, 1, 2, -1);
    assert_eq!(
        diff_ub(
            Stores {
                intervals: &intervals,
                diffs: &tight
            },
            1,
            2,
            HOPS
        ),
        -1
    );
}

#[test]
fn test_diff_ub_of_a_key_with_itself_is_zero() {
    let s = Stores {
        intervals: &Intervals::new(),
        diffs: &Dbc::new(),
    };
    assert_eq!(diff_ub(s, 7, 7, HOPS), 0);
}

#[test]
fn test_diff_ub_is_pos_inf_when_neither_store_bounds_the_pair() {
    let s = Stores {
        intervals: &Intervals::new(),
        diffs: &Dbc::new(),
    };
    assert_eq!(diff_ub(s, 1, 2, HOPS), POS_INF);
}

#[test]
fn test_diff_ub_against_kappa_zero_reads_the_terms_own_bounds() {
    // κ0 is the constant zero, so the degenerate directions are the per-term
    // upper bound and the negated lower bound — the identity the whole module
    // leans on to make a non-negativity proof an ordinary interval.
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, -3, 11);
    let s = Stores {
        intervals: &intervals,
        diffs: &Dbc::new(),
    };
    assert_eq!(diff_ub(s, 1, SENTINEL_KEY, HOPS), 11);
    assert_eq!(diff_ub(s, SENTINEL_KEY, 1, HOPS), 3);
}

#[test]
fn test_sum_ub_is_pos_inf_when_one_addend_is_unbounded() {
    // Unproven must dominate: a tight bound on one addend cannot cancel an
    // unknown on the other, or the sum would read as bounded when it is not.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, SENTINEL_KEY, -100);
    edge(&mut diffs, 1, 2, -100);
    let s = Stores {
        intervals: &Intervals::new(),
        diffs: &diffs,
    };
    assert_eq!(sum_ub(s, [1, 3], 2, HOPS), POS_INF);
}

#[test]
fn test_sum_ub_cancels_a_shift_the_length_also_carries() {
    // The SwissTable mirror: meta.length == cap + 16, write at slot + cap under
    // slot < 16. Neither `slot + cap` nor its bound is storable, but splitting
    // gives (slot − κ0) + (cap − len) = 15 + (−16) = −1, i.e. `slot + cap < len`.
    let (slot, cap, len) = (1u32, 2u32, 3u32);
    let mut diffs = Dbc::new();
    edge(&mut diffs, slot, SENTINEL_KEY, 15); // slot ≤ 15   (the guard `slot < 16`)
    edge(&mut diffs, cap, len, -16); // cap − len ≤ −16 (len == cap + 16)
    let s = Stores {
        intervals: &Intervals::new(),
        diffs: &diffs,
    };
    assert_eq!(sum_ub(s, [slot, cap], len, HOPS), -1);
}

#[test]
fn test_sum_ub_takes_the_tighter_of_the_two_splits() {
    // Both assignments are valid bounds, so the answer must be the min — picking
    // a fixed side would silently lose whichever chain is shorter.
    let (a, b, lo) = (1u32, 2u32, 3u32);
    let mut diffs = Dbc::new();
    edge(&mut diffs, a, SENTINEL_KEY, 10);
    edge(&mut diffs, b, lo, 0); // split (a,b): 10 + 0  = 10
    edge(&mut diffs, b, SENTINEL_KEY, 1);
    edge(&mut diffs, a, lo, 2); // split (b,a):  1 + 2  =  3
    let s = Stores {
        intervals: &Intervals::new(),
        diffs: &diffs,
    };
    assert_eq!(sum_ub(s, [a, b], lo, HOPS), 3);
}

/// Minimum weight over every path (≤ `hops` edges) from `src` to `dst`, by
/// exhaustive DFS — deliberately unlike the relaxation `diff_ub` rides.
fn brute_min_path(edges: &[(u32, u32, i128)], src: u32, dst: u32, hops: u32) -> i128 {
    if src == dst {
        return 0;
    }
    fn dfs(edges: &[(u32, u32, i128)], cur: u32, dst: u32, hops: u32, acc: i128, best: &mut i128) {
        if hops == 0 {
            return;
        }
        for &(lo, hi, c) in edges {
            if lo == cur {
                let next = acc.saturating_add(c);
                if hi == dst && next < *best {
                    *best = next;
                }
                dfs(edges, hi, dst, hops - 1, next, best);
            }
        }
    }
    let mut best = POS_INF;
    dfs(edges, src, dst, hops, 0, &mut best);
    best
}

#[test]
fn test_sum_ub_agrees_with_the_brute_force_oracle_on_a_dag() {
    // The split, over a DAG (edges only from lower to higher key ⟹ no cycle ⟹
    // shortest path well-defined): for every ordered triple, the answer must
    // equal the best of the two hand-computed splits. A sign or side error
    // surfaces here rather than in a hand-picked case. Intervals are left empty
    // so this pins the *split* alone; their composition is swept separately.
    let edges: Vec<(u32, u32, i128)> = vec![
        (0, 1, 4),
        (0, 2, 9),
        (1, 2, -3),
        (1, 3, 7),
        (2, 3, -5),
        (0, 3, 20),
    ];
    let mut diffs = Dbc::new();
    for &(lo, hi, c) in &edges {
        edge(&mut diffs, hi, lo, c);
    }
    let intervals = Intervals::new();
    let s = Stores {
        intervals: &intervals,
        diffs: &diffs,
    };
    for a in 0..4u32 {
        for b in 0..4u32 {
            for lo in 0..4u32 {
                let split = |x: u32, y: u32| {
                    let l = brute_min_path(&edges, SENTINEL_KEY, x, HOPS);
                    let r = brute_min_path(&edges, lo, y, HOPS);
                    if l == POS_INF || r == POS_INF {
                        POS_INF
                    } else {
                        l.saturating_add(r)
                    }
                };
                let expect = split(a, b).min(split(b, a));
                assert_eq!(sum_ub(s, [a, b], lo, HOPS), expect, "sum ({a}+{b}) − {lo}");
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────
// The exhaustive oracle: every small valuation the stores permit.
// ─────────────────────────────────────────────────────────────────

/// Keys `1..=3` range over `LO..=HI`; key 0 is κ0, pinned to zero.
const LO: i128 = -3;
const HI: i128 = 4;
const KEYS: usize = 3;

/// Every valuation of keys `1..=KEYS` over `LO..=HI`, with κ0 at index 0.
fn valuations() -> Vec<[i128; KEYS + 1]> {
    let span = (HI - LO + 1) as usize;
    let mut out = Vec::new();
    for n in 0..span.pow(KEYS as u32) {
        let mut v = [0i128; KEYS + 1];
        let mut rest = n;
        for slot in v.iter_mut().skip(1) {
            *slot = LO + (rest % span) as i128;
            rest /= span;
        }
        out.push(v);
    }
    out
}

/// `true` when a concrete valuation satisfies every seeded fact.
fn permitted(v: &[i128; KEYS + 1], edges: &[(u32, u32, i128)], ivls: &Intervals) -> bool {
    edges
        .iter()
        .all(|&(hi, lo, c)| v[hi as usize] - v[lo as usize] <= c)
        && ivls.iter().all(|(&k, &i)| match i {
            Interval::Empty => false,
            Interval::Range { lo, hi } => {
                (lo == NEG_INF || v[k as usize] >= lo) && (hi == POS_INF || v[k as usize] <= hi)
            }
        })
}

/// The obligation, evaluated concretely.
fn really_in_bounds(v: &[i128; KEYS + 1], o: &Obligation) -> bool {
    let idx = v[o.index.base as usize] + o.index.shift.map_or(0, |s| v[s as usize]) + o.index.off;
    let bound = match o.bound {
        Bound::Const(n) => n,
        Bound::Key(k) => v[k as usize],
    };
    idx >= 0 && idx < bound
}

/// `true` when at least one valuation on the grid satisfies the store — the
/// brute-force feasibility oracle, independent of anything the domain computes.
///
/// The monotonicity properties below quantify over *facts*, and a store no
/// valuation satisfies holds none: it entails every bound, which this module
/// refuses to read as a proof (see [`Stores::diffs`]). Adding a contradiction is
/// therefore not "gaining a fact", and losing an elision to one is the intended
/// behaviour rather than a monotonicity break. Grid-limited, so a store
/// satisfiable only outside `LO..=HI` is skipped as well — that costs coverage,
/// never correctness.
fn feasible(vals: &[[i128; KEYS + 1]], edges: &[(u32, u32, i128)], ivls: &Intervals) -> bool {
    vals.iter().any(|v| permitted(v, edges, ivls))
}

/// Every small edge set over the tracked keys, at `n` edges.
fn edge_sets(n: usize) -> Vec<Vec<(u32, u32, i128)>> {
    let mut singles = Vec::new();
    for hi in 0..=KEYS as u32 {
        for lo in 0..=KEYS as u32 {
            if hi == lo {
                continue;
            }
            for c in [-2i128, -1, 0, 2] {
                singles.push((hi, lo, c));
            }
        }
    }
    let mut sets: Vec<Vec<(u32, u32, i128)>> = vec![Vec::new()];
    for _ in 0..n {
        let mut next = Vec::new();
        for s in &sets {
            for &e in &singles {
                let mut s2 = s.clone();
                s2.push(e);
                next.push(s2);
            }
        }
        sets = next;
    }
    sets
}

#[test]
fn prop_discharge_is_sound_over_every_small_two_edge_store() {
    // The soundness direction, which is the one a wrong answer corrupts memory
    // over: whenever `discharge` says proven, no permitted valuation may put the
    // access out of bounds. Exhaustive over two-edge stores and the obligation
    // shapes (plain / shifted / offset, term / constant bound).
    let vals = valuations();
    let obligations = [
        Obligation {
            index: Index::plain(1),
            bound: Bound::Key(2),
        },
        Obligation {
            index: Index::offset(1, 1),
            bound: Bound::Key(2),
        },
        Obligation {
            index: Index::offset(1, -1),
            bound: Bound::Key(2),
        },
        Obligation {
            index: Index::plain(1),
            bound: Bound::Const(3),
        },
        Obligation {
            index: Index {
                base: 1,
                shift: Some(3),
                off: 0,
            },
            bound: Bound::Key(2),
        },
    ];
    let mut proven = 0usize;
    for es in edge_sets(2) {
        let mut diffs = Dbc::new();
        for &(hi, lo, c) in &es {
            relational::tighten(&mut diffs, DiffKey::new(hi, lo), c);
        }
        let intervals = Intervals::new();
        let s = Stores {
            intervals: &intervals,
            diffs: &diffs,
        };
        for o in &obligations {
            if !discharge(o, s, HOPS) {
                continue;
            }
            proven += 1;
            for v in &vals {
                assert!(
                    !permitted(v, &es, &intervals) || really_in_bounds(v, o),
                    "discharged {o:?} over {es:?} but {v:?} is out of bounds"
                );
            }
        }
    }
    assert!(
        proven > 0,
        "the oracle proved nothing — it is testing an empty set"
    );
}

#[test]
fn prop_discharge_is_sound_when_intervals_carry_the_facts() {
    // The same soundness sweep with the facts on the *interval* side, so a sign
    // slip in the interval-to-difference conversion cannot hide behind the
    // relational store answering first.
    let vals = valuations();
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    let ends = [NEG_INF, -1, 0, 1, 3, POS_INF];
    let mut proven = 0usize;
    for &ilo in &ends {
        for &ihi in &ends {
            for &llo in &ends {
                if Interval::range(ilo, ihi).is_empty() {
                    continue;
                }
                let mut intervals = Intervals::new();
                intervals.insert(1, Interval::range(ilo, ihi));
                intervals.insert(2, Interval::range(llo, POS_INF));
                let s = Stores {
                    intervals: &intervals,
                    diffs: &Dbc::new(),
                };
                if !discharge(&o, s, HOPS) {
                    continue;
                }
                proven += 1;
                for v in &vals {
                    assert!(
                        !permitted(v, &[], &intervals) || really_in_bounds(v, &o),
                        "discharged over i∈[{ilo},{ihi}] len≥{llo} but {v:?} is out of bounds"
                    );
                }
            }
        }
    }
    assert!(proven > 0, "no interval-only obligation was proven");
}

#[test]
fn prop_discharge_is_sound_when_both_stores_carry_facts() {
    // The composition itself — the module's reason to exist — against the same
    // brute-force oracle. Its two siblings each hold one store empty, so the
    // shifted index is the shape that exercises what neither reaches: `sum_ub`
    // and `lower_holds` add two terms whose bounds may come from *different*
    // stores, and every one of those four `diff_ub` calls composes a relational
    // answer with an interval one.
    //
    // ⊥ is deliberately absent from the interval shapes: it asserts
    // unreachability, so `permitted` admits no valuation and the oracle would
    // pass vacuously. That branch has its own test.
    let vals = valuations();
    let obligations = [
        Obligation {
            index: Index {
                base: 1,
                shift: Some(3),
                off: 0,
            },
            bound: Bound::Key(2),
        },
        Obligation {
            index: Index {
                base: 1,
                shift: Some(3),
                off: 1,
            },
            bound: Bound::Key(2),
        },
    ];
    // ⊤, a floor only, a ceiling only, both — the four ways a term can be known.
    let shapes = [
        (NEG_INF, POS_INF),
        (0, POS_INF),
        (NEG_INF, 1),
        (0, 1),
        (1, 3),
    ];
    // Obligations proven by the two stores together that *neither* store proves
    // alone. This is the count the sweep exists to cover; a `min` that stopped
    // composing would leave it at zero while every soundness assertion still
    // held.
    let mut composed = 0usize;
    for es in edge_sets(1) {
        let mut diffs = Dbc::new();
        for &(hi, lo, c) in &es {
            relational::tighten(&mut diffs, DiffKey::new(hi, lo), c);
        }
        for &(blo, bhi) in &shapes {
            for &(llo, lhi) in &shapes {
                for &(slo, shi) in &shapes {
                    let mut intervals = Intervals::new();
                    ivl(&mut intervals, 1, blo, bhi);
                    ivl(&mut intervals, 2, llo, lhi);
                    ivl(&mut intervals, 3, slo, shi);
                    let both = Stores {
                        intervals: &intervals,
                        diffs: &diffs,
                    };
                    for o in &obligations {
                        if !discharge(o, both, HOPS) {
                            continue;
                        }
                        let diffs_alone = discharge(
                            o,
                            Stores {
                                intervals: &Intervals::new(),
                                diffs: &diffs,
                            },
                            HOPS,
                        );
                        let intervals_alone = discharge(
                            o,
                            Stores {
                                intervals: &intervals,
                                diffs: &Dbc::new(),
                            },
                            HOPS,
                        );
                        if !diffs_alone && !intervals_alone {
                            composed += 1;
                        }
                        for v in &vals {
                            assert!(
                                !permitted(v, &es, &intervals) || really_in_bounds(v, o),
                                "discharged {o:?} over {es:?} + {intervals:?} but {v:?} is out of \
                                 bounds"
                            );
                        }
                    }
                }
            }
        }
    }
    assert!(
        composed > 0,
        "no obligation was proven by the two stores together that neither proved \
         alone — the sweep is not testing the composition"
    );
}

#[test]
fn prop_discharge_never_weakens_when_a_store_gains_a_fact() {
    // Monotonicity: adding a fact can only prove more. A tier that re-solves
    // after seeding one more edge must never *lose* an elision it already had,
    // or an unrelated seeding order would flicker the optimisation.
    let vals = valuations();
    let base_edges = [(1u32, 2u32, -1i128)];
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    let mut diffs = Dbc::new();
    for &(hi, lo, c) in &base_edges {
        relational::tighten(&mut diffs, DiffKey::new(hi, lo), c);
    }
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, POS_INF);
    let before = discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &diffs,
        },
        HOPS,
    );
    let mut checked = 0usize;
    for extra in edge_sets(1) {
        let all: Vec<(u32, u32, i128)> = base_edges.iter().chain(extra.iter()).copied().collect();
        if !feasible(&vals, &all, &intervals) {
            continue; // a contradiction is not a gained fact — see `feasible`
        }
        let mut more = diffs.clone();
        for &(hi, lo, c) in &extra {
            relational::tighten(&mut more, DiffKey::new(hi, lo), c);
        }
        let after = discharge(
            &o,
            Stores {
                intervals: &intervals,
                diffs: &more,
            },
            HOPS,
        );
        assert!(
            !before || after,
            "adding {extra:?} lost an already-proven obligation"
        );
        checked += 1;
    }
    assert!(
        before,
        "the base store must prove the obligation to test anything"
    );
    assert!(
        checked > 0,
        "every extension was filtered out — the sweep is empty"
    );
}

#[test]
fn prop_more_hops_only_ever_proves_more() {
    // The hop cap trades reach for compile time and nothing else: raising it
    // must never turn a proven obligation unproven, or the budget would be a
    // correctness knob rather than a performance one.
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    let vals = valuations();
    let intervals = Intervals::new();
    let mut proven = 0usize;
    for es in edge_sets(2) {
        if !feasible(&vals, &es, &intervals) {
            continue; // an unsatisfiable store proves nothing at any budget
        }
        let mut diffs = Dbc::new();
        for &(hi, lo, c) in &es {
            relational::tighten(&mut diffs, DiffKey::new(hi, lo), c);
        }
        let s = Stores {
            intervals: &intervals,
            diffs: &diffs,
        };
        for hops in 1..5u32 {
            let here = discharge(&o, s, hops);
            assert!(
                !here || discharge(&o, s, hops + 1),
                "hops {hops} proved {es:?} but {} did not",
                hops + 1
            );
            proven += usize::from(here);
        }
    }
    assert!(
        proven > 0,
        "no store proved the obligation at any budget — the implication is vacuous"
    );
}

/// A store whose relational half is contradictory, with the *lower* half of the
/// obligation carried soundly by the interval store — so the only thing under
/// test is whether the upper half accepts a vacuous relational answer.
///
/// `edges` are the difference constraints; `1` is the index and `2` the length.
fn contradictory_store_verdict(edges: &[(u32, u32, i128)]) -> Verdict {
    let mut diffs = Dbc::new();
    for &(hi, lo, c) in edges {
        edge(&mut diffs, hi, lo, c);
    }
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, POS_INF); // i ≥ 0, a real fact
    verdict(
        &Obligation {
            index: Index::plain(1),
            bound: Bound::Key(2),
        },
        Stores {
            intervals: &intervals,
            diffs: &diffs,
        },
        HOPS,
    )
}

#[test]
fn test_discharge_reads_a_bottom_difference_edge_as_unproven_not_as_unreachable() {
    // The relational twin of the ⊥-interval refusal below. `MaxBound(NEG_INF)`
    // is ⊥ and is *storable* — `MapLattice::set` only drops ⊤ — so a single such
    // edge on the index makes the shortest path −∞, which clears any limit. One
    // entry would otherwise unguard this access and every other one naming the
    // term, with no other fact in either store.
    let v = contradictory_store_verdict(&[(1, 2, NEG_INF)]);
    assert!(
        !v.upper,
        "a ⊥ difference edge must prove nothing, exactly as a ⊥ interval does"
    );
    assert!(
        v.lower,
        "the interval store still carries the half it proved"
    );
}

#[test]
fn test_discharge_reads_a_negative_cycle_as_unproven_not_as_unreachable() {
    // The same contradiction spelled as a walk: `i − len ≤ −1` together with
    // `len − i ≤ −1` says `0 ≤ −2`. Each relaxation round drives the bound
    // further down, so read as a number the store proves `i < len` — and would
    // prove any other limit just as well. It is unsatisfiable, so it proves
    // nothing.
    let v = contradictory_store_verdict(&[(1, 2, -1), (2, 1, -1)]);
    assert!(!v.upper, "an unsatisfiable store discharges nothing");
    assert!(v.lower);
}

#[test]
fn test_discharge_still_proves_a_bound_across_a_satisfiable_cycle() {
    // The guard must refuse contradictions, not cycles: `i − len ≤ −1` with
    // `len − i ≤ 5` is a perfectly satisfiable loop in the constraint graph, and
    // the bound it proves is real. Refusing it would trade a correctness fix for
    // a precision regression on every loop-carried relation.
    let v = contradictory_store_verdict(&[(1, 2, -1), (2, 1, 5)]);
    assert!(v.upper, "a satisfiable cycle still proves i < len");
    assert!(v.lower);
    assert!(v.proven());
}

#[test]
fn test_discharge_reads_an_empty_interval_as_unproven_not_as_unreachable() {
    // ⊥ sits at the contradictory end of the lattice, so read literally every
    // bound naming the key holds vacuously and the obligation discharges. This
    // store refuses that reading, and the three positions below are where the
    // refusal has to hold: a plain index's `base` (the one key BOTH halves ask
    // about, so the widest reach), the `len` subtrahend, and an addend of a
    // shifted index.
    let plain = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    let bare = Stores {
        intervals: &Intervals::new(),
        diffs: &Dbc::new(),
    };
    assert!(
        !discharge(&plain, bare, HOPS),
        "with no facts at all the obligation must be unproven — otherwise the ⊥ \
         assertions below would prove nothing"
    );

    // `base`: one map entry would otherwise have unguarded this access and every
    // other access on the term.
    let mut empty_base = Intervals::new();
    empty_base.insert(1, Interval::empty());
    assert_eq!(
        verdict(
            &plain,
            Stores {
                intervals: &empty_base,
                diffs: &Dbc::new()
            },
            HOPS
        ),
        Verdict {
            upper: false,
            lower: false
        },
        "⊥ on the index proves neither half"
    );

    // ⊤ — what "no information" actually is — reaches the same verdict. The two
    // ends of the lattice are deliberately indistinguishable *here*, because the
    // only reading that differs is the unsafe one.
    let mut top_base = Intervals::new();
    top_base.insert(1, Interval::top());
    assert_eq!(
        verdict(
            &plain,
            Stores {
                intervals: &top_base,
                diffs: &Dbc::new()
            },
            HOPS
        ),
        Verdict {
            upper: false,
            lower: false
        }
    );

    // `len` appears only in the upper half; ⊥ there must not discharge it.
    let mut empty_len = Intervals::new();
    empty_len.insert(2, Interval::empty());
    assert_eq!(
        verdict(
            &plain,
            Stores {
                intervals: &empty_len,
                diffs: &Dbc::new()
            },
            HOPS
        ),
        Verdict {
            upper: false,
            lower: false
        }
    );

    // A shifted index sums two bounds. Under the vacuous reading `NEG_INF`
    // crossed the sum unchanged once the co-addend was bounded, which is how a
    // single ⊥ reached an obligation naming three terms.
    let shifted = Obligation {
        index: Index {
            base: 1,
            shift: Some(3),
            off: 0,
        },
        bound: Bound::Key(2),
    };
    let mut empty_shift = Intervals::new();
    empty_shift.insert(3, Interval::empty());
    ivl(&mut empty_shift, 1, 0, 1); // base ∈ [0, 1]
    ivl(&mut empty_shift, 2, 0, POS_INF); // len ≥ 0
    assert!(
        !discharge(
            &shifted,
            Stores {
                intervals: &empty_shift,
                diffs: &Dbc::new()
            },
            HOPS
        ),
        "⊥ on an addend must not carry through the sum — `len ≥ 0` alone never \
         bounded `base + shift` below it"
    );
}

#[test]
fn test_a_crossed_range_is_the_accident_the_refusal_protects_against() {
    // `Interval::range` normalises `lo > hi` to ⊥, so a floor and a ceiling
    // computed independently and never cross-checked produce one without any
    // caller ever meaning "unreachable". That is why the vacuous reading is
    // refused rather than documented as a precondition: the precondition would
    // be violated by arithmetic, not by intent.
    let crossed = Interval::range(5, 4);
    assert!(crossed.is_empty(), "a crossed range normalises to ⊥");
    let mut intervals = Intervals::new();
    intervals.insert(1, crossed);
    assert!(!discharge(
        &Obligation {
            index: Index::plain(1),
            bound: Bound::Key(2),
        },
        Stores {
            intervals: &intervals,
            diffs: &Dbc::new()
        },
        HOPS
    ));
}

#[test]
fn test_an_empty_interval_withdraws_no_bound_the_other_store_carries() {
    // The refusal is not a poison pill: ⊥ adds no bound of its own, and the
    // difference store still answers. An unrelated ⊥ entry must leave a proven
    // obligation proven.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, 2, -1); // i − len ≤ −1
    edge(&mut diffs, 0, 1, 0); //  κ0 − i ≤ 0
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    let mut intervals = Intervals::new();
    assert!(discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &diffs
        },
        HOPS
    ));
    intervals.insert(3, Interval::empty());
    assert!(
        discharge(
            &o,
            Stores {
                intervals: &intervals,
                diffs: &diffs
            },
            HOPS
        ),
        "an unrelated ⊥ entry must not withdraw a proven bound"
    );
}

#[test]
fn test_verdict_separates_the_two_halves() {
    // The whole reason the halves are reported apart: `i < len` with no floor
    // and `i >= 0` with no ceiling are both "not proven", and a caller told only
    // that cannot tell which fact it is missing.
    let mut upper_only = Dbc::new();
    edge(&mut upper_only, 1, 2, -1);
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    let v = verdict(
        &o,
        Stores {
            intervals: &Intervals::new(),
            diffs: &upper_only,
        },
        HOPS,
    );
    assert_eq!(
        v,
        Verdict {
            upper: true,
            lower: false
        }
    );
    assert!(!v.proven());

    let mut lower_only = Intervals::new();
    ivl(&mut lower_only, 1, 0, POS_INF);
    let v = verdict(
        &o,
        Stores {
            intervals: &lower_only,
            diffs: &Dbc::new(),
        },
        HOPS,
    );
    assert_eq!(
        v,
        Verdict {
            upper: false,
            lower: true
        }
    );
}

// ─────────────────────────────────────────────────────────────────
// The concrete-window judgment the lowering calls instead of its own
// hand-rolled `0 <= index < len`.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_window_standing_judges_each_endpoint_and_the_length() {
    // In bounds, entirely negative, reaching past the length, and unknown — the
    // four answers in one place.
    assert_eq!(
        window_standing(Some(0), Some(4), Some(4)),
        WindowStanding::InBounds
    );
    assert_eq!(
        window_standing(Some(-3), Some(0), Some(4)),
        WindowStanding::Negative
    );
    assert_eq!(
        window_standing(Some(5), Some(6), Some(4)),
        WindowStanding::PastBound {
            lo: 5,
            hi: 6,
            len: 4
        }
    );
    assert_eq!(
        window_standing(None, None, Some(4)),
        WindowStanding::Unknown
    );
}

#[test]
fn test_window_standing_judges_the_length_in_i128_not_the_windows_width() {
    // A `u64` window's exclusive top is `2^64`. Read as a `u64` that top is `0`,
    // which would put the window *inside* a length-4 array; judged in `i128` it
    // stays past the length, so the guard is kept rather than elided.
    assert_eq!(
        window_standing(Some(0), Some(1i128 << 64), Some(4)),
        WindowStanding::PastBound {
            lo: 0,
            hi: 1i128 << 64,
            len: 4
        }
    );
}

#[test]
fn test_window_standing_without_a_length_still_answers_the_negative_half() {
    // A dynamic array has no length, so only the half that needs none is decided:
    // an entirely negative window is rejected, anything else keeps the check.
    assert_eq!(
        window_standing(Some(-1), Some(0), None),
        WindowStanding::Negative
    );
    assert_eq!(
        window_standing(Some(0), Some(4), None),
        WindowStanding::Unknown
    );
}

#[test]
fn test_window_standing_of_an_empty_window_proves_and_rejects_nothing() {
    // `lo >= hi` is dead code: no elision, no error, whichever end is unknown.
    assert_eq!(
        window_standing(Some(5), Some(2), Some(6)),
        WindowStanding::Unknown
    );
    assert_eq!(
        window_standing(Some(3), Some(3), Some(8)),
        WindowStanding::Unknown
    );
}

#[test]
fn test_discharge_a_zero_hop_budget_still_proves_from_the_intervals() {
    // Both halves are interval facts, so no difference walk is needed and a zero
    // hop budget must not refuse them.
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, 4);
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Const(5),
    };
    assert!(discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &Dbc::new()
        },
        0
    ));
}

#[test]
fn test_discharge_a_length_one_relational_hop_away_is_out_of_reach_at_a_zero_budget() {
    let mut diffs = Dbc::new();
    edge(&mut diffs, 1, 2, -1); // i − len ≤ −1
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, POS_INF); // i ≥ 0
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Key(2),
    };
    let stores = Stores {
        intervals: &intervals,
        diffs: &diffs,
    };
    assert!(!discharge(&o, stores, 0), "reaching len takes a hop");
    assert!(discharge(&o, stores, 1));
}

#[test]
fn test_discharge_a_constant_bound_at_the_sentinel_is_never_cleared() {
    // `n − 1` at `n = i128::MIN` must saturate to the sentinel, which no index
    // clears; a wrapping subtraction would clear every index.
    let mut intervals = Intervals::new();
    ivl(&mut intervals, 1, 0, 0);
    let o = Obligation {
        index: Index::plain(1),
        bound: Bound::Const(NEG_INF),
    };
    assert!(!discharge(
        &o,
        Stores {
            intervals: &intervals,
            diffs: &Dbc::new()
        },
        HOPS
    ));
}

#[test]
fn test_add_of_a_term_bound_is_unbounded_when_either_addend_is() {
    assert_eq!(add(POS_INF, -5), POS_INF);
    assert_eq!(add(-5, POS_INF), POS_INF);
    assert_eq!(add(3, 4), 7);
}

#[test]
fn test_sub_saturates_at_the_sentinels_instead_of_wrapping() {
    assert_eq!(sub(NEG_INF, 1), NEG_INF);
    assert_eq!(sub(POS_INF, -1), POS_INF);
    assert_eq!(sub(5, 3), 2);
}

#[test]
fn test_index_offset_carries_no_shift_and_plain_carries_no_offset() {
    assert_eq!(
        Index::offset(3, -2),
        Index {
            base: 3,
            shift: None,
            off: -2
        }
    );
    assert_eq!(
        Index::plain(3),
        Index {
            base: 3,
            shift: None,
            off: 0
        }
    );
}
