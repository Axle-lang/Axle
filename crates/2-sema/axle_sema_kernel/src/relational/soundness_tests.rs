//! Adversarial soundness of the difference-bound domain, against brute force.
//!
//! A difference store means a set of valuations: every assignment of integers
//! to its keys, κ0 held at zero, under which each edge `hi − lo ≤ c` holds. An
//! operation is sound when the set it answers for contains every valuation the
//! program can reach; one valuation too few lets a consumer drop a bounds
//! check that was protecting a real access, and nothing goes red.
//!
//! A bound a query answers is judged twice: against the valuations, and, since
//! the window holds no model that reaches a bound past three (or past six
//! between two keys), against the exact shortest path of the store.
//!
//! So every primitive is confronted with the valuations themselves: thousands
//! of stores drawn from a fixed-seed generator, over four keys whose values
//! range over a small window, each result checked against every valuation it
//! must keep. The transfers that rest on a premise (a mask, a quotient, a
//! clamp, a grow, a scaling, a wrapping step) are checked against the concrete
//! operation they model. A last group feeds the sentinel and near-sentinel
//! bounds to every primitive, which must answer without overflowing.
//!
//! Split from `tests.rs`: that file carries the worked examples, this one the
//! properties, and a property that fails names the store that broke it.

use std::collections::BTreeMap;

use axle_common::IntKind;

use super::*;
use crate::dataflow::lattice::Lifted;
use crate::interval::Interval;

// ─────────────────────────────────────────────────────────────────────
// Harness
// ─────────────────────────────────────────────────────────────────────

/// κ0 and three tracked keys.
const KEYS: usize = 4;

/// Values a tracked key ranges over: `[-WINDOW, WINDOW]`.
const WINDOW: i128 = 3;

/// A budget past the longest simple path over [`KEYS`] keys, so a query is
/// exact; the capped budgets are checked separately.
const HOPS: u32 = 16;

/// The capped budgets a query is also asked under.
const SHORT_HOPS: [u32; 3] = [1, 2, HOPS];

/// How many random stores each property is checked over.
const STORES: usize = 1200;

/// The most edges a random store holds.
const MAX_EDGES: u64 = 6;

/// The largest constant a random edge carries, either sign.
const MAX_BOUND: i128 = 4;

/// The fixed seed every property starts from, so a failure reproduces.
const SEED: u64 = 0x9e37_79b9_7f4a_7c15;

/// One assignment of a value to every key; index 0 is κ0 and holds zero.
type Valuation = [i128; KEYS];

/// A xorshift generator: deterministic, dependency-free, and good enough to
/// spread small stores over their space.
struct Generator {
    state: u64,
}

impl Generator {
    fn new() -> Self {
        Generator { state: SEED }
    }

    fn next(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    /// A value in `0..n`.
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// A value in `lo..=hi`.
    fn between(&mut self, lo: i128, hi: i128) -> i128 {
        let span = (hi - lo + 1) as u64;
        lo + self.below(span) as i128
    }

    /// A key, κ0 included.
    fn key(&mut self) -> u32 {
        self.below(KEYS as u64) as u32
    }

    /// A tracked key, κ0 excluded.
    fn tracked_key(&mut self) -> u32 {
        1 + self.below(KEYS as u64 - 1) as u32
    }

    /// A store of up to [`MAX_EDGES`] edges between distinct keys.
    fn store(&mut self) -> Dbc {
        let mut d = Dbc::new();
        for _ in 0..self.below(MAX_EDGES + 1) {
            let hi = self.key();
            let lo = self.key();
            if hi != lo {
                tighten(
                    &mut d,
                    DiffKey::new(hi, lo),
                    self.between(-MAX_BOUND, MAX_BOUND),
                );
            }
        }
        d
    }

    /// A random subset of the keys.
    fn keys(&mut self) -> Vec<u32> {
        (0..KEYS as u32).filter(|_| self.below(2) == 0).collect()
    }
}

/// Every valuation of the window, κ0 at zero.
fn valuations() -> Vec<Valuation> {
    let range = -WINDOW..=WINDOW;
    let mut out = Vec::new();
    for a in range.clone() {
        for b in range.clone() {
            for c in range.clone() {
                out.push([0, a, b, c]);
            }
        }
    }
    out
}

/// Whether `v` satisfies every edge of `d`. A bound at ⊥ holds of nothing.
fn holds(d: &Dbc, v: &Valuation) -> bool {
    d.iter()
        .all(|(dk, mb)| mb.limit != NEG_INF && v[dk.hi as usize] - v[dk.lo as usize] <= mb.limit)
}

/// Whether `v` satisfies every edge of a batch.
fn holds_edges(edges: &[(DiffKey, MaxBound)], v: &Valuation) -> bool {
    edges
        .iter()
        .all(|(dk, mb)| v[dk.hi as usize] - v[dk.lo as usize] <= mb.limit)
}

/// The valuations of the window `d` admits.
fn models(d: &Dbc) -> Vec<Valuation> {
    valuations().into_iter().filter(|v| holds(d, v)).collect()
}

/// `v` with `key` set to `value`.
fn with(v: &Valuation, key: u32, value: i128) -> Valuation {
    let mut out = *v;
    out[key as usize] = value;
    out
}

/// Every shortest path between two keys: an exact Floyd–Warshall over the four
/// keys, independent of the hop budget. `dist[lo][hi]` bounds `hi − lo`, and
/// [`POS_INF`] means no path connects them.
fn shortest_paths(d: &Dbc) -> [[i128; KEYS]; KEYS] {
    let mut dist = [[POS_INF; KEYS]; KEYS];
    for (i, row) in dist.iter_mut().enumerate() {
        row[i] = 0;
    }
    for (dk, mb) in d.iter() {
        let cell = &mut dist[dk.lo as usize][dk.hi as usize];
        *cell = (*cell).min(mb.limit);
    }
    for k in 0..KEYS {
        for i in 0..KEYS {
            for j in 0..KEYS {
                if dist[i][k] != POS_INF && dist[k][j] != POS_INF {
                    let through = dist[i][k].saturating_add(dist[k][j]);
                    dist[i][j] = dist[i][j].min(through);
                }
            }
        }
    }
    dist
}

/// Whether the edges hold a cycle of negative weight.
fn has_negative_cycle(d: &Dbc) -> bool {
    let dist = shortest_paths(d);
    (0..KEYS).any(|i| dist[i][i] < 0)
}

/// The tightest bound `d` entails on `hi − lo`, [`POS_INF`] when it entails
/// none, and `None` when `d` is contradictory (a bound is then arbitrary). A
/// difference store over the integers is satisfiable exactly when it holds no
/// negative cycle, and the shortest path is attained by a model, so this is
/// the exact answer the enumeration of models only approximates inside its
/// window.
fn exact_bound(d: &Dbc, hi: u32, lo: u32) -> Option<i128> {
    let dist = shortest_paths(d);
    match (0..KEYS).any(|i| dist[i][i] < 0) {
        true => None,
        false => Some(dist[lo as usize][hi as usize]),
    }
}

/// Whether `answer` as a bound on `hi − lo` undercuts what `d` entails: some
/// model reaches `exact_bound`, so a smaller answer is false of it.
fn is_too_tight(d: &Dbc, hi: u32, lo: u32, answer: i128) -> bool {
    exact_bound(d, hi, lo).is_some_and(|exact| answer < exact)
}

/// Run `check` over [`STORES`] random stores.
fn for_each_store(mut check: impl FnMut(&mut Generator, &Dbc)) {
    let mut g = Generator::new();
    for _ in 0..STORES {
        let d = g.store();
        check(&mut g, &d);
    }
}

// ─────────────────────────────────────────────────────────────────────
// Queries
// ─────────────────────────────────────────────────────────────────────

/// A query bounds the difference in every valuation the store admits, under
/// every hop budget.
#[test]
fn test_query_diff_bounds_every_model_under_every_budget() {
    for_each_store(|_, d| {
        let admitted = models(d);
        for hi in 0..KEYS as u32 {
            for lo in 0..KEYS as u32 {
                for hops in SHORT_HOPS {
                    let q = query_diff(d, hi, lo, hops);
                    assert!(
                        !is_too_tight(d, hi, lo, q),
                        "{d:?}: {hi} - {lo} <= {q} undercuts the shortest path at {hops} hops"
                    );
                    for v in &admitted {
                        assert!(
                            v[hi as usize] - v[lo as usize] <= q,
                            "{d:?}: {hi} - {lo} <= {q} broken by {v:?} at {hops} hops"
                        );
                    }
                }
            }
        }
    });
}

/// A proof bounds every model, and a store reported infeasible has none.
#[test]
fn test_query_diff_bound_proves_only_what_every_model_keeps() {
    for_each_store(|_, d| {
        let admitted = models(d);
        for hi in 0..KEYS as u32 {
            for lo in 0..KEYS as u32 {
                match query_diff_bound(d, hi, lo, HOPS) {
                    DiffBound::Proven(c) => {
                        assert!(!is_too_tight(d, hi, lo, c), "{d:?}: {hi} - {lo} <= {c}");
                        for v in &admitted {
                            assert!(v[hi as usize] - v[lo as usize] <= c, "{d:?} {v:?}");
                        }
                    }
                    DiffBound::Infeasible => {
                        assert!(admitted.is_empty(), "{d:?} reported infeasible");
                        assert!(has_negative_cycle(d), "{d:?} reported infeasible");
                    }
                    DiffBound::Unproven => {}
                }
            }
        }
    });
}

/// The bound a query proves on `hi − lo`, between two tracked keys or between
/// a key and κ0, reaches the shortest path however far from zero that is: the
/// window of the enumeration cannot hide an answer that is too tight.
#[test]
fn test_query_diff_never_undercuts_the_shortest_path() {
    let mut beyond_the_window = 0;
    for_each_store(|_, d| {
        for hi in 0..KEYS as u32 {
            for lo in 0..KEYS as u32 {
                let Some(exact) = exact_bound(d, hi, lo) else {
                    continue;
                };
                if exact != POS_INF && exact.abs() > WINDOW {
                    beyond_the_window += 1;
                }
                for hops in SHORT_HOPS {
                    let q = query_diff(d, hi, lo, hops);
                    assert!(q >= exact, "{d:?}: {hi} - {lo} <= {q}, entailed {exact}");
                }
                if let DiffBound::Proven(c) = query_diff_bound(d, hi, lo, HOPS) {
                    assert!(
                        c >= exact,
                        "{d:?}: {hi} - {lo} proven {c}, entailed {exact}"
                    );
                }
            }
        }
    });
    assert!(
        beyond_the_window > 0,
        "no sampled bound lies past the enumeration window"
    );
}

/// A single edge past the window: the answer 3 for `v1 − κ0 ≤ 4` is false, and
/// no model inside the window can say so.
#[test]
fn test_query_diff_keeps_a_bound_past_the_window() {
    const EDGE_BOUND: i128 = 4;
    let mut d = Dbc::new();
    tighten(&mut d, DiffKey::new(1, 0), EDGE_BOUND);
    const { assert!(EDGE_BOUND > WINDOW) };
    assert!(models(&d).iter().all(|v| v[1] - v[0] < EDGE_BOUND));
    assert!(is_too_tight(&d, 1, 0, EDGE_BOUND - 1));
    assert!(query_diff(&d, 1, 0, HOPS) >= EDGE_BOUND);
}

/// The property is not vacuous: a store whose true bound is 5, across two
/// edges, is answered soundly by the engine and caught when the answer is
/// weakened by one.
#[test]
fn test_is_too_tight_catches_an_answer_weakened_by_one() {
    const FIRST: i128 = 2;
    const SECOND: i128 = 3;
    const CHAINED: i128 = FIRST + SECOND;
    let mut d = Dbc::new();
    tighten(&mut d, DiffKey::new(1, 0), FIRST);
    tighten(&mut d, DiffKey::new(2, 1), SECOND);
    assert_eq!(exact_bound(&d, 2, 0), Some(CHAINED));
    let answer = query_diff(&d, 2, 0, HOPS);
    assert!(
        !is_too_tight(&d, 2, 0, answer),
        "the engine answered {answer}"
    );
    assert!(is_too_tight(&d, 2, 0, answer.min(CHAINED) - 1));
    assert!(is_too_tight(&d, 2, 0, CHAINED - 1));
    assert!(!is_too_tight(&d, 2, 0, CHAINED));
    let mut contradictory = d.clone();
    tighten(&mut contradictory, DiffKey::new(0, 2), -CHAINED - 1);
    assert_eq!(exact_bound(&contradictory, 2, 0), None);
    assert!(!is_too_tight(&contradictory, 2, 0, i128::MIN));
}

/// The contradiction test never fires on a store with a model.
#[test]
fn test_is_unsatisfiable_never_fires_on_a_satisfiable_store() {
    for_each_store(|_, d| {
        if d.is_unsatisfiable(HOPS) {
            assert!(models(d).is_empty(), "{d:?}");
            assert!(has_negative_cycle(d), "{d:?}");
        }
    });
}

// ─────────────────────────────────────────────────────────────────────
// Narrow and forget
// ─────────────────────────────────────────────────────────────────────

/// Tightening is exactly the conjunction with the new edge.
#[test]
fn test_tighten_admits_exactly_the_conjunction() {
    for_each_store(|g, d| {
        let (hi, lo) = (g.key(), g.key());
        if hi == lo {
            return;
        }
        let c = g.between(-MAX_BOUND, MAX_BOUND);
        let mut after = d.clone();
        tighten(&mut after, DiffKey::new(hi, lo), c);
        let expected: Vec<Valuation> = models(d)
            .into_iter()
            .filter(|v| v[hi as usize] - v[lo as usize] <= c)
            .collect();
        assert_eq!(models(&after), expected, "{d:?} + {hi} - {lo} <= {c}");
    });
}

/// Forgetting a key keeps every valuation the old store admitted, whatever the
/// key is reassigned to.
#[test]
fn test_forget_keys_keeps_every_model_with_the_key_reassigned() {
    for_each_store(|g, d| {
        let key = g.tracked_key();
        let mut after = d.clone();
        forget_keys(&mut after, &[key]);
        for v in models(d) {
            for value in -WINDOW..=WINDOW {
                assert!(holds(&after, &with(&v, key, value)), "{d:?} forget {key}");
            }
        }
    });
}

/// Eliminating a key keeps every model with the key reassigned, and on a
/// store without a negative cycle it answers every query among the other keys
/// exactly as before.
#[test]
fn test_eliminate_key_projects_soundly_and_exactly() {
    for_each_store(|g, d| {
        let key = g.tracked_key();
        let mut after = d.clone();
        eliminate_key(&mut after, key);
        for v in models(d) {
            for value in -WINDOW..=WINDOW {
                assert!(
                    holds(&after, &with(&v, key, value)),
                    "{d:?} eliminate {key}"
                );
            }
        }
        if has_negative_cycle(d) {
            return;
        }
        for hi in (0..KEYS as u32).filter(|&k| k != key) {
            for lo in (0..KEYS as u32).filter(|&k| k != key) {
                assert_eq!(
                    query_diff(&after, hi, lo, HOPS),
                    query_diff(d, hi, lo, HOPS),
                    "{d:?} eliminate {key}: {hi} - {lo}"
                );
            }
        }
    });
}

// ─────────────────────────────────────────────────────────────────────
// Re-assertion after a change
// ─────────────────────────────────────────────────────────────────────

/// The shifted edges hold once the key has moved by the shift.
#[test]
fn test_shifted_edges_hold_after_the_shift() {
    for_each_store(|g, d| {
        let key = g.tracked_key();
        let delta = g.between(-WINDOW, WINDOW);
        let edges = shifted_edges(d, key, delta);
        for v in models(d) {
            let moved = with(&v, key, v[key as usize] + delta);
            assert!(holds_edges(&edges, &moved), "{d:?} shift {key} by {delta}");
        }
    });
}

/// The lower edges hold once the key has risen by any amount.
#[test]
fn test_lower_edges_hold_after_any_rise() {
    for_each_store(|g, d| {
        let key = g.tracked_key();
        let edges = lower_edges(d, key);
        for v in models(d) {
            for rise in 0..=WINDOW {
                let risen = with(&v, key, v[key as usize] + rise);
                assert!(holds_edges(&edges, &risen), "{d:?} raise {key} by {rise}");
            }
        }
    });
}

/// The values a key of a fixed-width kind is drawn from near its edges, where
/// a step wraps.
fn edge_values(kind: IntKind) -> [i128; 7] {
    [
        kind.min(),
        kind.min() + 1,
        -1,
        0,
        1,
        kind.max() - 1,
        kind.max(),
    ]
}

/// A wrapping step keeps only edges still true of the wrapped value: each
/// store relates one machine-integer key to a free one and to κ0, and the key
/// is stepped by amounts that do and do not cross its window.
#[test]
fn test_shifted_wrapping_edges_hold_after_the_wrapped_step() {
    const STEPPED: u32 = 1;
    const OTHER: u32 = 2;
    const STEPS: [i128; 6] = [-200, -3, -1, 1, 3, 200];
    let mut g = Generator::new();
    for kind in [IntKind::I8, IntKind::U8] {
        let values = edge_values(kind).map(|v| kind.wrap(v));
        for _ in 0..STORES {
            let mut d = Dbc::new();
            for _ in 0..g.below(MAX_EDGES + 1) {
                let (hi, lo) = match g.below(4) {
                    0 => (STEPPED, OTHER),
                    1 => (OTHER, STEPPED),
                    2 => (STEPPED, SENTINEL_KEY),
                    _ => (SENTINEL_KEY, STEPPED),
                };
                tighten(&mut d, DiffKey::new(hi, lo), g.between(-300, 300));
            }
            let delta = STEPS[g.below(STEPS.len() as u64) as usize];
            let edges = shifted_wrapping_edges(&d, STEPPED, delta, kind, HOPS);
            for &x in &values {
                for &y in &values {
                    let v = [0, x, y, 0];
                    if !holds(&d, &v) {
                        continue;
                    }
                    let stepped = with(&v, STEPPED, kind.wrap(x + delta));
                    assert!(
                        holds_edges(&edges, &stepped),
                        "{kind:?} {d:?}: step {delta} from {v:?}"
                    );
                }
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// Merges and widening
// ─────────────────────────────────────────────────────────────────────

/// A merge admits every valuation either side admitted.
#[test]
fn test_join_admits_both_operands() {
    for_each_store(|g, a| {
        let b = g.store();
        let joined = a.join(&b);
        for v in models(a).iter().chain(models(&b).iter()) {
            assert!(holds(&joined, v), "{a:?} ⊔ {b:?} lost {v:?}");
        }
    });
}

/// A widening admits both operands, and a chain of widenings settles.
#[test]
fn test_widen_admits_both_operands_and_settles() {
    for_each_store(|g, a| {
        let b = g.store();
        let widened = a.widen(&b);
        for v in models(a).iter().chain(models(&b).iter()) {
            assert!(holds(&widened, v), "{a:?} ∇ {b:?} lost {v:?}");
        }
        let mut state = a.clone();
        let mut settled = false;
        for _ in 0..=(MAX_EDGES as usize + 2) {
            let next = state.widen(&state.join(&g.store()));
            if next == state {
                settled = true;
                break;
            }
            state = next;
        }
        assert!(settled, "widening from {a:?} did not settle");
    });
}

/// A pinned merge admits every valuation a reached input admitted.
#[test]
fn test_meet_pinned_admits_every_reached_input() {
    for_each_store(|g, a| {
        let b = g.store();
        let (his, los) = (g.keys(), g.keys());
        let states = [
            Lifted::Facts(a.clone()),
            Lifted::Facts(b.clone()),
            Lifted::Unreached,
        ];
        let Lifted::Facts(merged) = meet_pinned(&states, &his, &los, HOPS) else {
            panic!("two reached inputs merge into a reached state");
        };
        for v in models(a).iter().chain(models(&b).iter()) {
            assert!(
                holds(&merged, v),
                "{a:?} ⊓ {b:?} over {his:?}×{los:?} lost {v:?}"
            );
        }
    });
}

/// Pinning and closing materialise only entailed edges: the admitted set does
/// not move.
#[test]
fn test_pin_pairs_and_close_over_change_no_model() {
    for_each_store(|g, d| {
        let before = models(d);
        let (his, los) = (g.keys(), g.keys());
        let mut pinned = d.clone();
        pin_pairs(&mut pinned, &his, &los, HOPS);
        assert_eq!(models(&pinned), before, "{d:?} pinned over {his:?}×{los:?}");
        let keys = g.keys();
        let mut closed = d.clone();
        close_over(&mut closed, &keys, HOPS);
        assert_eq!(models(&closed), before, "{d:?} closed over {keys:?}");
        let mut by_closure = d.clone();
        KeyClosure::over(&keys, HOPS).close(&mut by_closure);
        assert_eq!(
            by_closure, closed,
            "{d:?}: the memoised closure answers the same"
        );
    });
}

// ─────────────────────────────────────────────────────────────────────
// Summaries across a call
// ─────────────────────────────────────────────────────────────────────

/// A summary holds in every model of the body it summarises, and so does the
/// intersection of two.
#[test]
fn test_summarize_and_intersect_admit_every_model_of_their_sources() {
    for_each_store(|g, a| {
        let interface = g.keys();
        let summary = summarize(a, &interface, HOPS);
        for v in models(a) {
            assert!(holds(&summary, &v), "{a:?} summarised over {interface:?}");
        }
        let b = g.store();
        let both = intersect(&[a.clone(), b.clone()]);
        for v in models(a).iter().chain(models(&b).iter()) {
            assert!(holds(&both, v), "{a:?} ∩ {b:?} lost {v:?}");
        }
    });
}

/// Renaming through a permutation that fixes κ0 admits exactly the permuted
/// models, and instantiating absorbs the renamed summary into the caller.
#[test]
fn test_rename_and_instantiate_follow_the_key_permutation() {
    const PERMUTATIONS: [[u32; KEYS]; 3] = [[0, 2, 3, 1], [0, 3, 1, 2], [0, 1, 3, 2]];
    for_each_store(|g, d| {
        let perm = PERMUTATIONS[g.below(PERMUTATIONS.len() as u64) as usize];
        let map: BTreeMap<u32, u32> = (0..KEYS as u32).map(|k| (k, perm[k as usize])).collect();
        let renamed = rename(d, &map);
        let permuted = |u: &Valuation| {
            let mut v = [0; KEYS];
            for k in 0..KEYS {
                v[perm[k] as usize] = u[k];
            }
            v
        };
        let mut expected: Vec<Valuation> = models(d).iter().map(permuted).collect();
        expected.sort_unstable();
        let mut got = models(&renamed);
        got.sort_unstable();
        assert_eq!(got, expected, "{d:?} renamed by {perm:?}");

        let caller = g.store();
        let mut absorbed = caller.clone();
        instantiate_into(&mut absorbed, d, &map);
        let both: Vec<Valuation> = models(&caller)
            .into_iter()
            .filter(|v| holds(&renamed, v))
            .collect();
        assert_eq!(models(&absorbed), both, "{d:?} into {caller:?}");
        let mut tightened = caller.clone();
        tighten_into(&mut tightened, &renamed);
        assert_eq!(
            tightened, absorbed,
            "instantiating is renaming then tightening"
        );
    });
}

// ─────────────────────────────────────────────────────────────────────
// Premise-gated transfers, against the operation they model
// ─────────────────────────────────────────────────────────────────────

/// The operands a modelled operation is applied to, wider than the window.
const OPERANDS: std::ops::RangeInclusive<i128> = -8..=8;

/// A refused transfer leaves the store as it found it.
fn assert_untouched(before: &Dbc, after: &Dbc, what: &str) {
    assert_eq!(
        before, after,
        "{what}: a refused transfer changed the store"
    );
}

/// `slot = x & mask` lies in what the transfer stores, for every `x`.
#[test]
fn test_bound_mask_admits_every_masked_value() {
    for_each_store(|g, d| {
        let (slot, mask) = (g.tracked_key(), g.tracked_key());
        let mut after = d.clone();
        match bound_mask(&mut after, slot, mask, HOPS) {
            Gate::TargetIsOperand => {
                assert_eq!(slot, mask, "refused over distinct keys");
                assert_untouched(d, &after, "mask over itself");
            }
            Gate::Applied => {
                for v in models(d) {
                    for x in OPERANDS {
                        let masked = x & v[mask as usize];
                        if (-WINDOW..=WINDOW).contains(&masked) && masked == v[slot as usize] {
                            assert!(holds(&after, &v), "{d:?} mask {slot} by {mask}: {v:?}");
                        }
                    }
                }
            }
            Gate::PremiseUnproven | Gate::OffsetOverflow => assert_untouched(d, &after, "mask"),
        }
    });
}

/// A gate whose result is stored over its own operand would plant a self-edge,
/// and a negative one makes the store contradictory: every such gate refuses
/// the case and changes nothing.
#[test]
fn test_gates_never_apply_over_a_result_that_is_their_operand() {
    for_each_store(|g, d| {
        let key = g.tracked_key();
        let offset = g.between(-2, 2);
        let mut after = d.clone();
        assert_eq!(
            bound_quotient(&mut after, key, key, offset, HOPS),
            Gate::TargetIsOperand
        );
        let clamp = Clamp {
            target: key,
            operand: key,
            operand_offset: offset,
            bound: g.tracked_key(),
            bound_offset: g.between(-2, 2),
            outer: Extremum::Max,
        };
        assert_eq!(bound_clamp(&mut after, clamp, HOPS), Gate::TargetIsOperand);
        let min_clamp = Clamp {
            outer: Extremum::Min,
            ..clamp
        };
        assert_eq!(
            bound_clamp(&mut after, min_clamp, HOPS),
            Gate::TargetIsOperand
        );
        let scaling = Scaling {
            target: key,
            base: key,
            k: 2,
            c: 1,
            kind: IntKind::I64,
        };
        assert_eq!(
            scale_bound(&mut after, scaling, HOPS, HOPS),
            ScaleOutcome::TargetIsOperand
        );
        assert_untouched(d, &after, "a refused self-assignment");
    });
}

/// `target = (base + offset) / k` lies in what the transfer stores, for every
/// divisor `k ≥ 1`.
#[test]
fn test_bound_quotient_admits_every_quotient() {
    for_each_store(|g, d| {
        let (target, base) = (g.tracked_key(), g.tracked_key());
        let offset = g.between(-2, 2);
        let mut after = d.clone();
        match bound_quotient(&mut after, target, base, offset, HOPS) {
            Gate::TargetIsOperand => {
                assert_eq!(target, base, "refused over distinct keys");
                assert_untouched(d, &after, "quotient over itself");
            }
            Gate::Applied => {
                for v in models(d) {
                    for k in 1..=4 {
                        let quotient = (v[base as usize] + offset) / k;
                        if quotient == v[target as usize] {
                            assert!(holds(&after, &v), "{d:?} ({base}+{offset})/{k}: {v:?}");
                        }
                    }
                }
            }
            Gate::PremiseUnproven | Gate::OffsetOverflow => {
                assert_untouched(d, &after, "quotient");
            }
        }
    });
}

/// `target = min(a, b)` or `max(a, b)` lies in what the transfer stores.
#[test]
fn test_floor_extremum_admits_both_extrema() {
    for_each_store(|g, d| {
        let (target, a, b) = (g.tracked_key(), g.tracked_key(), g.tracked_key());
        if target == a || target == b {
            return;
        }
        let mut after = d.clone();
        match floor_extremum(&mut after, target, a, b, HOPS) {
            Gate::Applied => {
                for v in models(d) {
                    let (x, y) = (v[a as usize], v[b as usize]);
                    if v[target as usize] == x.min(y) || v[target as usize] == x.max(y) {
                        assert!(holds(&after, &v), "{d:?} extremum of {a}, {b}: {v:?}");
                    }
                }
            }
            Gate::PremiseUnproven | Gate::OffsetOverflow | Gate::TargetIsOperand => {
                assert_untouched(d, &after, "extremum");
            }
        }
    });
}

/// A clamp's result lies in what the transfer stores, whatever value it clamps.
#[test]
fn test_bound_clamp_admits_every_clamped_value() {
    for_each_store(|g, d| {
        let (target, operand, bound) = (g.tracked_key(), g.tracked_key(), g.tracked_key());
        if target == bound {
            return;
        }
        let outer = match g.below(2) {
            0 => Extremum::Max,
            _ => Extremum::Min,
        };
        let clamp = Clamp {
            target,
            operand,
            operand_offset: g.between(-2, 2),
            bound,
            bound_offset: g.between(-2, 2),
            outer,
        };
        let mut after = d.clone();
        match bound_clamp(&mut after, clamp, HOPS) {
            Gate::TargetIsOperand => {
                assert_eq!(target, operand, "refused over distinct keys");
                assert_untouched(d, &after, "clamp over its operand");
            }
            Gate::Applied => {
                for v in models(d) {
                    let x = v[operand as usize] + clamp.operand_offset;
                    let b = v[bound as usize] + clamp.bound_offset;
                    for w in OPERANDS {
                        let clamped = match outer {
                            Extremum::Max => w.min(x).max(b),
                            Extremum::Min => w.max(x).min(b),
                        };
                        if clamped == v[target as usize] {
                            assert!(holds(&after, &v), "{d:?} {clamp:?}: {v:?}");
                        }
                    }
                }
            }
            Gate::PremiseUnproven | Gate::OffsetOverflow => {
                assert_untouched(d, &after, "clamp");
            }
        }
    });
}

/// The edges a grow proves hold once the capacity has been multiplied.
#[test]
fn test_grown_edges_hold_after_the_capacity_grows() {
    for_each_store(|g, d| {
        let cap = g.tracked_key();
        let excluded = vec![g.tracked_key()];
        let keys: Vec<u32> = (0..KEYS as u32).collect();
        let Some(edges) = grown_edges(d, cap, &excluded, &keys, HOPS) else {
            return;
        };
        for v in models(d) {
            for factor in 2..=3 {
                let grown = with(&v, cap, v[cap as usize] * factor);
                assert!(holds_edges(&edges, &grown), "{d:?} grow {cap} by {factor}");
            }
        }
    });
}

/// `target = base · k + c` lies in what the transfer stores.
#[test]
fn test_scale_bound_admits_every_scaled_value() {
    for_each_store(|g, d| {
        let (target, base) = (g.tracked_key(), g.tracked_key());
        let k = g.between(1, 3);
        let c = g.between(0, 2);
        let mut after = d.clone();
        let scaling = Scaling {
            target,
            base,
            k,
            c,
            kind: IntKind::I64,
        };
        match scale_bound(&mut after, scaling, HOPS, HOPS) {
            ScaleOutcome::TargetIsOperand => {
                assert_eq!(target, base, "refused over distinct keys");
                assert_untouched(d, &after, "scale over its base");
            }
            ScaleOutcome::Applied => {
                for v in models(d) {
                    if v[base as usize] * k + c == v[target as usize] {
                        assert!(holds(&after, &v), "{d:?} {target} = {base}*{k}+{c}: {v:?}");
                    }
                }
            }
            ScaleOutcome::BaseMayBeNegative
            | ScaleOutcome::MayOverflow { .. }
            | ScaleOutcome::InvalidScaling { .. } => assert_untouched(d, &after, "scale"),
        }
    });
}

/// The edges a passed bounds check establishes hold of every index it let
/// through.
#[test]
fn test_checked_access_edges_hold_of_every_admitted_index() {
    for index in 0..KEYS as u32 {
        for length in 0..KEYS as u32 {
            let edges = checked_access_edges(DiffKey::new(index, length));
            if index == SENTINEL_KEY || index == length {
                assert!(edges.is_empty(), "{index} - {length}");
                continue;
            }
            for v in valuations() {
                let i = v[index as usize];
                if 0 <= i && i < v[length as usize] {
                    assert!(holds_edges(&edges, &v), "{index} < {length}: {v:?}");
                }
            }
        }
    }
}

/// What a family guarantees is a bound every member proves.
#[test]
fn test_loosest_guarantee_is_proven_by_every_member() {
    let mut g = Generator::new();
    for _ in 0..STORES {
        let family: Vec<Option<i128>> = (0..g.below(4))
            .map(|_| match g.below(5) {
                0 => None,
                _ => Some(g.between(-MAX_BOUND, MAX_BOUND)),
            })
            .collect();
        let cap = g.between(-MAX_BOUND, MAX_BOUND);
        if let Some(c) = loosest_guarantee(family.clone(), cap) {
            assert!(c <= cap, "{family:?} under {cap}");
            for member in &family {
                let proven = member.expect("a family with a silent member guarantees nothing");
                assert!(proven <= c, "{family:?}: {c} is not the loosest");
            }
        }
    }
}

/// A relation a pair of type windows implies holds of every value in them.
#[test]
fn test_type_windows_imply_only_what_every_windowed_value_keeps() {
    const HI: u8 = 1;
    const LO: u8 = 2;
    let mut g = Generator::new();
    for _ in 0..STORES {
        let mut windows = TypeWindows::new(0u8);
        let (a, b) = (g.between(-WINDOW, WINDOW), g.between(-WINDOW, WINDOW));
        let (c, e) = (g.between(-WINDOW, WINDOW), g.between(-WINDOW, WINDOW));
        windows.note(HI, Interval::range(a.min(b), a.max(b)));
        windows.note(LO, Interval::range(c.min(e), c.max(e)));
        let bound = g.between(-2 * WINDOW, 2 * WINDOW);
        if windows.implies(HI, LO, bound) {
            for x in a.min(b)..=a.max(b) {
                for y in c.min(e)..=c.max(e) {
                    assert!(
                        x - y <= bound,
                        "[{a},{b}] - [{c},{e}] <= {bound} at {x}, {y}"
                    );
                }
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// Sentinels and extremes: no primitive may overflow
// ─────────────────────────────────────────────────────────────────────

/// Bounds at and next to the sentinels, and far from zero.
const EXTREMES: [i128; 9] = [
    NEG_INF,
    NEG_INF + 1,
    -(1 << 100),
    -1,
    0,
    1,
    1 << 100,
    POS_INF - 1,
    POS_INF,
];

/// Every primitive answers over stores and arguments at the extremes of
/// `i128` without overflowing, and the answers keep their direction: a capped
/// query never undercuts the exact one, a bound at ⊥ makes the store
/// contradictory, and a gated transfer either applies or changes nothing.
#[test]
fn test_every_primitive_survives_extreme_bounds() {
    let mut g = Generator::new();
    for _ in 0..STORES {
        let mut d = Dbc::new();
        for _ in 0..g.below(MAX_EDGES + 1) {
            let (hi, lo) = (g.key(), g.key());
            if hi != lo {
                let c = EXTREMES[g.below(EXTREMES.len() as u64) as usize];
                tighten(&mut d, DiffKey::new(hi, lo), c);
            }
        }
        let extreme = EXTREMES[g.below(EXTREMES.len() as u64) as usize];
        let key = g.tracked_key();
        let other = 1 + key % (KEYS as u32 - 1);

        for hi in 0..KEYS as u32 {
            for lo in 0..KEYS as u32 {
                let exact = query_diff(&d, hi, lo, HOPS);
                for hops in SHORT_HOPS {
                    assert!(query_diff(&d, hi, lo, hops) >= exact, "{d:?}");
                }
                let _ = query_diff_bound(&d, hi, lo, HOPS);
            }
        }
        if d.iter().any(|(_, mb)| mb.limit == NEG_INF) {
            assert!(d.is_unsatisfiable(HOPS), "{d:?} holds a bound at ⊥");
        }
        let _ = d.is_unsatisfiable(HOPS);
        let _ = shifted_edges(&d, key, extreme);
        let _ = lower_edges(&d, key);
        let _ = shifted_wrapping_edges(&d, key, extreme, IntKind::I64, HOPS);
        let _ = shifted_wrapping_edges(&d, key, extreme, IntKind::U8, HOPS);

        let mut eliminated = d.clone();
        eliminate_key(&mut eliminated, key);
        let mut pinned = d.clone();
        pin_pairs(
            &mut pinned,
            &[key, SENTINEL_KEY],
            &[other, SENTINEL_KEY],
            HOPS,
        );
        let mut closed = d.clone();
        close_over(&mut closed, &[0, 1, 2, 3], HOPS);
        let _ = summarize(&d, &[0, key], HOPS);
        let _ = d.join(&closed);
        let _ = d.widen(&pinned);

        let mut gated = d.clone();
        let _ = bound_mask(&mut gated, key, other, HOPS);
        let _ = bound_quotient(&mut gated, key, other, extreme, HOPS);
        let clamp = Clamp {
            target: key,
            operand: other,
            operand_offset: extreme,
            bound: SENTINEL_KEY,
            bound_offset: EXTREMES[g.below(EXTREMES.len() as u64) as usize],
            outer: Extremum::Min,
        };
        let _ = bound_clamp(&mut gated, clamp, HOPS);
        let _ = grown_edges(&gated, key, &[], &[0, 1, 2, 3], HOPS);
        let mut scaled = d.clone();
        let scaling = Scaling {
            target: key,
            base: other,
            k: extreme,
            c: extreme,
            kind: IntKind::I64,
        };
        match scale_bound(&mut scaled, scaling, HOPS, HOPS) {
            ScaleOutcome::Applied => assert!(extreme >= 1, "applied with k = {extreme}"),
            ScaleOutcome::InvalidScaling { .. }
            | ScaleOutcome::TargetIsOperand
            | ScaleOutcome::BaseMayBeNegative
            | ScaleOutcome::MayOverflow { .. } => assert_eq!(scaled, d),
        }
        let _ = loosest_guarantee([Some(extreme), Some(NEG_INF)], extreme);
    }
}
