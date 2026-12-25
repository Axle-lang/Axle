//! Unit + exhaustive-oracle tests for the fact store and the single
//! non-negativity reader.
//!
//! Two things are under test. First, that [`FactStore`] accumulates by
//! intersection and normalises the two spellings of "nothing" into one, so the
//! order sources deposit in cannot change what is known. Second — the point of
//! the module — that [`is_nonneg`] is **one** arithmetic: it agrees with a
//! deposited floor and with a κ0 edge alike, and it parts company with
//! [`Interval::is_nonneg`] on exactly the input where the lattice reading is
//! vacuous.
//!
//! The property sweeps carry counters. A soundness property quantified over the
//! valuations a store permits is *vacuously true* on a store no valuation
//! satisfies, so a sweep that only ever produced contradictory stores would
//! pass while testing nothing; the counters assert the sweep actually reached
//! the cases it claims to cover.

use super::*;
use crate::relational::{DiffKey, MaxBound};

const HOPS: u32 = 4;
const SRC_A: SourceTag = SourceTag(1);
const SRC_B: SourceTag = SourceTag(2);
const SRC_C: SourceTag = SourceTag(3);

/// Set `hi − lo ≤ c` on a difference store.
fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
    dbc.set(DiffKey::new(hi, lo), MaxBound { limit: c });
}

/// The relational spelling of `key ≥ 0`: `κ0 − key ≤ 0`.
fn nonneg_edge(dbc: &mut Dbc, key: u32) {
    edge(dbc, SENTINEL_KEY, key, 0);
}

// ─────────────────────────────────────────────────────────────────
// The store: deposits intersect, and never loosen.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_meet_in_two_sources_produce_the_bracket_neither_proved() {
    // The whole reason the store exists: a floor from one pass and a ceiling
    // from another are a *window*, which either pass alone never concluded.
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(0, POS_INF), SRC_A);
    f.meet_in(1, Interval::range(NEG_INF, 7), SRC_B);
    assert_eq!(f.get(1), Interval::range(0, 7));
    assert_eq!(
        f.fact(1),
        Some(TermFact {
            interval: Interval::range(0, 7),
            source: SRC_B,
        })
    );
}

#[test]
fn test_meet_in_never_loosens_a_known_bound() {
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(0, 7), SRC_A);
    f.meet_in(1, Interval::range(0, 9), SRC_B);
    assert_eq!(
        f.get(1),
        Interval::range(0, 7),
        "a looser deposit is absorbed"
    );
    assert_eq!(
        f.source_of(1),
        Some(SRC_A),
        "a deposit that moved nothing takes no credit for the bound"
    );
}

#[test]
fn test_meet_in_of_top_stores_nothing() {
    // ⊤ is the absent-key default, so storing it would be a canonicity break —
    // `intervals()` must stay the sparse view `Stores` expects.
    let mut f = FactStore::new();
    f.meet_in(1, Interval::top(), SRC_A);
    assert!(f.intervals().is_empty());
    assert_eq!(f.get(1), Interval::top());
    assert_eq!(f.source_of(1), None);
    assert_eq!(f.fact(1), None);
}

#[test]
fn test_get_of_an_absent_key_is_top() {
    assert_eq!(FactStore::new().get(42), Interval::top());
}

#[test]
fn test_source_of_names_the_deposit_that_last_tightened() {
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(0, POS_INF), SRC_A);
    assert_eq!(f.source_of(1), Some(SRC_A));
    f.meet_in(1, Interval::range(0, 3), SRC_B);
    assert_eq!(f.source_of(1), Some(SRC_B));
}

#[test]
fn test_contradictions_lists_the_key_two_sources_disagreed_on() {
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(0, 4), SRC_A);
    f.meet_in(1, Interval::range(6, 9), SRC_B);
    f.meet_in(2, Interval::range(0, 4), SRC_C);
    assert_eq!(f.contradictions(), vec![(1, SRC_B)]);
    assert!(
        f.get(1).is_empty(),
        "the contradiction is kept, not discarded — it is real information"
    );
}

#[test]
fn test_contradictions_of_a_consistent_store_is_empty() {
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(0, 4), SRC_A);
    f.meet_in(1, Interval::range(2, 9), SRC_B);
    assert_eq!(f.get(1), Interval::range(2, 4));
    assert!(f.contradictions().is_empty());
}

#[test]
fn test_intervals_insert_normalises_a_crossed_range_to_bottom() {
    // `Interval::Range` is a public variant with public fields, so `lo <= hi` is
    // documentary; a caller that computes a floor and a ceiling separately can
    // build a range that denotes no value. `Intervals::insert` is the store's
    // only door, so a crossed range becomes ⊥ there — the gate is insertion
    // itself, not a reader remembered to normalise. Read verbatim it would bound
    // a term above by less than its own floor, a bound tighter than any real one.
    let raw = Interval::Range { lo: 5, hi: 3 };
    let diffs = Dbc::new();

    let mut gated = Intervals::new();
    gated.insert(1, raw);
    assert_eq!(
        gated.get(1),
        Some(&Interval::Empty),
        "the one insertion door stores a crossed range as ⊥, never verbatim"
    );
    assert_eq!(
        upper_of(
            1,
            Stores {
                intervals: &gated,
                diffs: &diffs
            },
            HOPS
        ),
        POS_INF,
        "a crossed range carries no bound at all once stored"
    );

    let mut f = FactStore::new();
    f.meet_in(1, raw, SRC_A);
    assert_eq!(f.get(1), Interval::Empty);
    assert_eq!(
        upper_of(1, f.with(&diffs), HOPS),
        POS_INF,
        "deposited, it is ⊥ and carries no bound at all"
    );
}

// ─────────────────────────────────────────────────────────────────
// One prover: the three spellings of a floor, one answer.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_is_nonneg_agrees_whether_the_floor_is_deposited_or_a_kappa_zero_edge() {
    // A syntactic pass depositing `[0, +∞)` and a relational pass seeding
    // `κ0 − k ≤ 0` state the same fact. Both must reach the same reader, or the
    // "which prover ran?" question comes back.
    let empty_diffs = Dbc::new();
    let mut by_deposit = FactStore::new();
    by_deposit.meet_in(1, Interval::range(0, POS_INF), SRC_A);
    assert!(is_nonneg(1, by_deposit.with(&empty_diffs), HOPS));

    let mut by_edge = Dbc::new();
    nonneg_edge(&mut by_edge, 1);
    let no_facts = FactStore::new();
    assert!(is_nonneg(1, no_facts.with(&by_edge), HOPS));
}

#[test]
fn test_is_nonneg_of_an_untracked_key_is_false() {
    let diffs = Dbc::new();
    assert!(
        !is_nonneg(9, FactStore::new().with(&diffs), HOPS),
        "⊤ proves nothing — an absent key keeps its check"
    );
}

#[test]
fn test_is_nonneg_of_kappa_zero_is_true() {
    let diffs = Dbc::new();
    assert!(is_nonneg(SENTINEL_KEY, FactStore::new().with(&diffs), HOPS));
}

#[test]
fn test_is_nonneg_refuses_a_negative_floor() {
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(-1, 9), SRC_A);
    let diffs = Dbc::new();
    assert!(!is_nonneg(1, f.with(&diffs), HOPS));
}

#[test]
fn test_is_nonneg_refuses_the_bottom_interval_that_interval_is_nonneg_accepts() {
    // The one input where the unified prover and the interval domain's own
    // predicate disagree, and the reason the unification is not cosmetic.
    //
    // `Interval::is_nonneg` reads ⊥ as *vacuously* non-negative — correct as a
    // lattice statement, since no value contradicts it. As a **proof** it is a
    // discharge bought in code that never runs, and ⊥ is reached by accident
    // (two independently-computed bounds that cross, a dead branch) far more
    // often than it is asserted. So the one prover refuses it, and says why.
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(0, 4), SRC_A);
    f.meet_in(1, Interval::range(-9, -1), SRC_B);
    let iv = f.get(1);
    assert!(iv.is_empty());
    assert!(
        iv.is_nonneg(),
        "the interval domain reads ⊥ as non-negative — vacuously true"
    );

    let diffs = Dbc::new();
    assert!(
        !is_nonneg(1, f.with(&diffs), HOPS),
        "the one prover refuses the vacuous reading"
    );
    assert_eq!(
        nonneg_proof(1, &f, &diffs, HOPS).why(),
        Why::RefusedVacuous { key: 1 }
    );
}

#[test]
fn test_is_nonneg_refuses_a_bottom_difference_edge() {
    // The relational twin: `MaxBound(NEG_INF)` is ⊥ and is storable, so one
    // edge would otherwise clear every floor on the term.
    let mut diffs = Dbc::new();
    edge(&mut diffs, SENTINEL_KEY, 1, NEG_INF);
    assert!(!is_nonneg(1, FactStore::new().with(&diffs), HOPS));
}

#[test]
fn test_is_nonneg_refuses_a_negative_cycle() {
    // The same contradiction spelled as a walk: `κ0 − t ≤ −1` with
    // `t − κ0 ≤ −1` says `0 ≤ −2`. Read as a number it proves `t ≥ 1`.
    let mut diffs = Dbc::new();
    edge(&mut diffs, SENTINEL_KEY, 1, -1);
    edge(&mut diffs, 1, SENTINEL_KEY, -1);
    assert!(!is_nonneg(1, FactStore::new().with(&diffs), HOPS));
}

#[test]
fn test_is_nonneg_still_proves_across_a_satisfiable_cycle() {
    // The refusal must reject contradictions, not cycles.
    let mut diffs = Dbc::new();
    edge(&mut diffs, SENTINEL_KEY, 1, 0); // t ≥ 0
    edge(&mut diffs, 1, SENTINEL_KEY, 5); // t ≤ 5
    assert!(is_nonneg(1, FactStore::new().with(&diffs), HOPS));
}

#[test]
fn test_is_nonneg_composes_a_floor_no_single_store_carries() {
    // `t1 ≥ t2` relationally, `t2 ≥ 0` from a deposit: neither store bounds
    // `t1` below on its own.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 2, 1, 0); // t2 − t1 ≤ 0, i.e. t1 ≥ t2
    let mut f = FactStore::new();
    f.meet_in(2, Interval::range(0, POS_INF), SRC_A);
    assert!(!is_nonneg(1, FactStore::new().with(&diffs), HOPS));
    assert!(!is_nonneg(1, f.with(&Dbc::new()), HOPS));
    assert!(
        is_nonneg(1, f.with(&diffs), HOPS),
        "the composition is the point: a relational hop onto a deposited floor"
    );
}

// ─────────────────────────────────────────────────────────────────
// The numeric readers.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_upper_of_reads_the_terms_ceiling_from_either_store() {
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(NEG_INF, 7), SRC_A);
    assert_eq!(upper_of(1, f.with(&Dbc::new()), HOPS), 7);

    let mut diffs = Dbc::new();
    edge(&mut diffs, 2, SENTINEL_KEY, 4); // t2 − κ0 ≤ 4
    assert_eq!(upper_of(2, FactStore::new().with(&diffs), HOPS), 4);
}

#[test]
fn test_upper_of_is_pos_inf_when_no_store_bounds_the_term() {
    assert_eq!(
        upper_of(1, FactStore::new().with(&Dbc::new()), HOPS),
        POS_INF
    );
}

#[test]
fn test_lower_of_reads_the_terms_floor() {
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(3, POS_INF), SRC_A);
    assert_eq!(lower_of(1, f.with(&Dbc::new()), HOPS), 3);
}

#[test]
fn test_lower_of_is_neg_inf_when_nothing_proves_a_floor() {
    assert_eq!(
        lower_of(1, FactStore::new().with(&Dbc::new()), HOPS),
        NEG_INF
    );
}

/// A store that relates nothing answers off the interval alone. A relation
/// between two other terms forces the walk, and both must read the same floor
/// and ceiling for every interval, ⊥ and ⊤ included.
#[test]
fn test_bounds_read_the_same_with_and_without_a_relation_to_walk() {
    const ASKED: u32 = 1;
    const NEIGHBOUR: u32 = 2;
    const ENDPOINTS: [i128; 7] = [NEG_INF, -3, -1, 0, 1, 3, POS_INF];
    let mut elsewhere = Dbc::new();
    edge(&mut elsewhere, 8, 9, 5);

    for lo in ENDPOINTS {
        for hi in ENDPOINTS {
            let mut f = FactStore::new();
            f.meet_in(ASKED, Interval::range(lo, hi), SRC_A);
            f.meet_in(NEIGHBOUR, Interval::range(-7, 7), SRC_B);
            let alone = Dbc::new();

            for key in [SENTINEL_KEY, ASKED, NEIGHBOUR] {
                assert_eq!(
                    lower_of(key, f.with(&alone), HOPS),
                    lower_of(key, f.with(&elsewhere), HOPS),
                    "floor of {key} under [{lo}, {hi}]"
                );
                assert_eq!(
                    upper_of(key, f.with(&alone), HOPS),
                    upper_of(key, f.with(&elsewhere), HOPS),
                    "ceiling of {key} under [{lo}, {hi}]"
                );
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────
// The justification: three refusals, told apart.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_nonneg_proof_reports_unbounded_when_no_budget_would_help() {
    let p = nonneg_proof(1, &FactStore::new(), &Dbc::new(), HOPS);
    assert!(!p.value);
    assert_eq!(
        p.why(),
        Why::Unbounded {
            hi: SENTINEL_KEY,
            lo: 1
        }
    );
}

#[test]
fn test_nonneg_proof_reports_the_hop_budget_when_the_walk_ran_out() {
    // A two-hop floor: `t1 ≥ t2` and `t2 ≥ 0`. At one hop the answer is not
    // "no fact" but "not yet reached", and only one of those is worth retrying.
    let mut diffs = Dbc::new();
    edge(&mut diffs, 2, 1, 0); // t2 − t1 ≤ 0
    nonneg_edge(&mut diffs, 2); // κ0 − t2 ≤ 0
    let f = FactStore::new();
    assert!(is_nonneg(1, f.with(&diffs), 2));

    let p = nonneg_proof(1, &f, &diffs, 1);
    assert!(!p.value);
    assert_eq!(
        p.why(),
        Why::HopBudgetExhausted {
            hi: SENTINEL_KEY,
            lo: 1,
            budget: 1
        }
    );
}

#[test]
fn test_nonneg_proof_names_the_source_that_carried_the_floor() {
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(0, POS_INF), SRC_A);
    let p = nonneg_proof(1, &f, &Dbc::new(), HOPS);
    assert!(p.value);
    assert_eq!(
        p.why(),
        Why::Interval {
            key: 1,
            source: Some(SRC_A)
        }
    );
}

#[test]
fn test_nonneg_proof_reports_the_relational_store_when_it_alone_answers() {
    let mut diffs = Dbc::new();
    nonneg_edge(&mut diffs, 1);
    let p = nonneg_proof(1, &FactStore::new(), &diffs, HOPS);
    assert!(p.value);
    assert_eq!(p.why(), Why::Relational { hops: HOPS });
}

#[test]
fn test_nonneg_proof_is_composed_when_both_stores_prove_it() {
    let mut diffs = Dbc::new();
    nonneg_edge(&mut diffs, 1);
    let mut f = FactStore::new();
    f.meet_in(1, Interval::range(0, POS_INF), SRC_A);
    assert_eq!(nonneg_proof(1, &f, &diffs, HOPS).why(), Why::Composed);
}

// ─────────────────────────────────────────────────────────────────
// Property: deposit order cannot change what is known.
// ─────────────────────────────────────────────────────────────────

/// The deposits the order sweep draws from — floors, ceilings, a window, a ⊤
/// (which must store nothing) and a pair that contradicts.
fn deposit_pool() -> Vec<(u32, Interval, SourceTag)> {
    vec![
        (1, Interval::range(0, POS_INF), SRC_A),
        (1, Interval::range(NEG_INF, 7), SRC_B),
        (1, Interval::range(-3, 3), SRC_C),
        (1, Interval::top(), SourceTag(4)),
        (2, Interval::range(0, 4), SRC_A),
        (2, Interval::range(6, 9), SRC_B),
    ]
}

fn run_deposits(ds: &[(u32, Interval, SourceTag)]) -> FactStore {
    let mut f = FactStore::new();
    for &(k, iv, s) in ds {
        f.meet_in(k, iv, s);
    }
    f
}

#[test]
fn prop_meet_in_is_order_independent_and_actually_meets() {
    let pool = deposit_pool();
    let n = pool.len();
    let mut compared = 0usize;
    let mut genuine_meets = 0usize;
    for i in 0..n {
        for j in 0..n {
            for k in 0..n {
                if i == j || j == k || i == k {
                    continue;
                }
                let mut sorted = [i, j, k];
                sorted.sort_unstable();
                let canonical = run_deposits(&[pool[sorted[0]], pool[sorted[1]], pool[sorted[2]]]);
                let permuted = run_deposits(&[pool[i], pool[j], pool[k]]);
                assert_eq!(
                    permuted.intervals(),
                    canonical.intervals(),
                    "deposit order changed what is known"
                );
                compared += 1;
                // A "genuine meet": the result on some key is strictly below
                // every deposit made on it — a bound no single source stated.
                if [i, j, k] == sorted {
                    for (&key, &result) in canonical.intervals().iter() {
                        let mine: Vec<Interval> = [i, j, k]
                            .iter()
                            .filter(|&&idx| pool[idx].0 == key)
                            .map(|&idx| pool[idx].1)
                            .collect();
                        if mine.len() >= 2 && mine.iter().all(|&d| result.le(d) && result != d) {
                            genuine_meets += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(compared > 0, "the order sweep ran on nothing");
    assert!(
        genuine_meets > 0,
        "no permutation produced a bound tighter than every deposit — the sweep \
         never exercised an actual intersection"
    );
}

// ─────────────────────────────────────────────────────────────────
// Property: soundness against a brute-force oracle, on a sweep that
// is proven not to be vacuous.
// ─────────────────────────────────────────────────────────────────

/// Tracked keys `1..=2` range over `LO..=HI`; key 0 is κ0, pinned to zero.
const KEYS: usize = 2;
const LO: i128 = -2;
const HI: i128 = 2;

/// Every valuation of keys `1..=KEYS` over the grid, with κ0 at index 0.
fn valuations() -> Vec<[i128; KEYS + 1]> {
    let mut out = Vec::new();
    for a in LO..=HI {
        for b in LO..=HI {
            out.push([0, a, b]);
        }
    }
    out
}

fn contains(iv: Interval, x: i128) -> bool {
    match iv {
        Interval::Empty => false,
        Interval::Range { lo, hi } => lo <= x && x <= hi,
    }
}

/// `true` when a concrete valuation satisfies every seeded fact.
fn permitted(v: &[i128; KEYS + 1], edges: &[(u32, u32, i128)], f: &FactStore) -> bool {
    edges
        .iter()
        .all(|&(hi, lo, c)| v[hi as usize] - v[lo as usize] <= c)
        && (1..=KEYS).all(|k| match f.intervals().get(k as u32) {
            Some(&iv) => contains(iv, v[k]),
            None => true,
        })
}

/// The candidate difference edges of the sweep.
fn edge_candidates() -> Vec<(u32, u32, i128)> {
    let mut out = Vec::new();
    for (hi, lo) in [(0u32, 1u32), (1, 0), (0, 2), (2, 0), (1, 2), (2, 1)] {
        for c in [-1i128, 0] {
            out.push((hi, lo, c));
        }
    }
    out
}

/// Every edge set of size 0, 1 or 2 over the candidates.
fn edge_sets() -> Vec<Vec<(u32, u32, i128)>> {
    let cands = edge_candidates();
    let mut out = vec![Vec::new()];
    for (i, &a) in cands.iter().enumerate() {
        out.push(vec![a]);
        for &b in cands.iter().skip(i + 1) {
            out.push(vec![a, b]);
        }
    }
    out
}

/// The per-key deposit choices: none, one of four, or a contradicting pair.
fn deposit_choices() -> Vec<Vec<Interval>> {
    let singles = [
        Interval::range(0, POS_INF),
        Interval::range(-2, -1),
        Interval::range(1, 2),
        Interval::range(-1, 1),
    ];
    let mut out: Vec<Vec<Interval>> = vec![Vec::new()];
    for (i, &a) in singles.iter().enumerate() {
        out.push(vec![a]);
        for &b in singles.iter().skip(i + 1) {
            out.push(vec![a, b]);
        }
    }
    out
}

/// The store holding `on_one` deposited against key 1 and `on_two` against
/// key 2 — two sources, so a contradicting pair is credited to one of them.
fn store_from(on_one: &[Interval], on_two: &[Interval]) -> FactStore {
    let mut f = FactStore::new();
    for &iv in on_one {
        f.meet_in(1, iv, SRC_A);
    }
    for &iv in on_two {
        f.meet_in(2, iv, SRC_B);
    }
    f
}

fn dbc_from(edges: &[(u32, u32, i128)]) -> Dbc {
    let mut d = Dbc::new();
    for &(hi, lo, c) in edges {
        edge(&mut d, hi, lo, c);
    }
    d
}

#[test]
fn prop_is_nonneg_is_sound_over_every_small_store() {
    // The oracle is the definition: whenever `is_nonneg` says proven, no
    // valuation the store permits may put the term below zero.
    let vals = valuations();
    let choices = deposit_choices();
    let mut proven_on_a_feasible_store = 0usize;
    let mut refused_on_a_feasible_store = 0usize;
    let mut valuations_checked = 0usize;

    for edges in edge_sets() {
        let diffs = dbc_from(&edges);
        for da in &choices {
            for db in &choices {
                let f = store_from(da, db);
                let permits: Vec<&[i128; KEYS + 1]> =
                    vals.iter().filter(|v| permitted(v, &edges, &f)).collect();
                let proven = is_nonneg(1, f.with(&diffs), HOPS);
                if proven {
                    for v in &permits {
                        assert!(
                            v[1] >= 0,
                            "is_nonneg proved a floor a permitted valuation breaks: \
                             v = {v:?}, edges = {edges:?}"
                        );
                        valuations_checked += 1;
                    }
                }
                if !permits.is_empty() {
                    if proven {
                        proven_on_a_feasible_store += 1;
                    } else {
                        refused_on_a_feasible_store += 1;
                    }
                }
            }
        }
    }

    // Without these the property passes on a sweep that proved nothing, or one
    // whose every store was contradictory (no permitted valuation ⇒ the
    // implication above is vacuously true).
    assert!(
        proven_on_a_feasible_store > 0,
        "the sweep never proved a floor on a satisfiable store"
    );
    assert!(
        refused_on_a_feasible_store > 0,
        "the sweep never refused one either — it is not discriminating"
    );
    assert!(
        valuations_checked > 0,
        "no permitted valuation was ever checked against a proof"
    );
}

/// A discriminant index for [`Why`], so the sweep can count which reasons it
/// actually reached without matching on payloads.
fn why_tag(w: Why) -> usize {
    match w {
        Why::Interval { .. } => 0,
        Why::Relational { .. } => 1,
        Why::Composed => 2,
        Why::Unbounded { .. } => 3,
        Why::HopBudgetExhausted { .. } => 4,
        Why::RefusedVacuous { .. } => 5,
    }
}

#[test]
fn prop_nonneg_proof_agrees_with_is_nonneg_and_reaches_every_reason() {
    let choices = deposit_choices();
    let mut seen = [0usize; 6];

    for edges in edge_sets() {
        let diffs = dbc_from(&edges);
        for da in &choices {
            for db in &choices {
                let f = store_from(da, db);
                let traced = nonneg_proof(1, &f, &diffs, HOPS);
                assert_eq!(
                    traced.value,
                    is_nonneg(1, f.with(&diffs), HOPS),
                    "the traced and hot paths must read the same primitives"
                );
                let tag = why_tag(traced.why());
                assert_eq!(
                    traced.value,
                    tag <= 2,
                    "a proving reason must accompany a proof, and only a proof"
                );
                seen[tag] += 1;
            }
        }
    }

    for (tag, label) in [
        (0, "Interval"),
        (1, "Relational"),
        (2, "Composed"),
        (3, "Unbounded"),
        (5, "RefusedVacuous"),
    ] {
        assert!(
            seen[tag] > 0,
            "the sweep never produced Why::{label} — it is not covering what it claims"
        );
    }
}
