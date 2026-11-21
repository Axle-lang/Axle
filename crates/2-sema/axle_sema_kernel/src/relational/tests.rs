//! Unit + property tests for the kernel difference-bound domain.

use super::*;

/// Set `hi − lo ≤ c` on a store.
fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
    dbc.set(DiffKey::new(hi, lo), MaxBound { limit: c });
}

// ─────────────────────────────────────────────────────────────────
// MaxBound is a lattice with the SAME discipline MapLattice needs:
// join = looser survives, widen = a loosening bound → ⊤ (terminates).
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_maxbound_bottom_top_are_neg_and_pos_inf() {
    assert_eq!(<MaxBound as Lattice>::bottom(), MaxBound { limit: NEG_INF });
    assert_eq!(<MaxBound as Lattice>::top(), MaxBound { limit: POS_INF });
}

#[test]
fn test_maxbound_join_takes_the_looser_bound() {
    assert_eq!(
        MaxBound { limit: -1 }.join(&MaxBound { limit: 3 }),
        MaxBound { limit: 3 }
    );
}

#[test]
fn test_maxbound_widen_loosening_bound_jumps_to_top() {
    // A bound that grows has no finite fixpoint → widen to ⊤ (dropped).
    assert_eq!(
        MaxBound { limit: 0 }.widen(&MaxBound { limit: 5 }),
        MaxBound { limit: POS_INF }
    );
    // A bound that does not loosen is kept (the fixpoint is reached).
    assert_eq!(
        MaxBound { limit: 3 }.widen(&MaxBound { limit: 1 }),
        MaxBound { limit: 3 }
    );
}

// ─────────────────────────────────────────────────────────────────
// query_diff — the composition that is the whole point of the domain.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_query_diff_composes_i_lt_n_and_n_le_len_to_i_lt_len() {
    // The dijkstra-style chain: i < n (i−n ≤ −1) ∧ n ≤ len (n−len ≤ 0)
    // ⟹ i < len (i−len ≤ −1). Keys: i=0, n=1, len=2.
    let mut dbc = Dbc::new();
    edge(&mut dbc, /*hi*/ 0, /*lo*/ 1, -1); // i − n ≤ −1
    edge(&mut dbc, /*hi*/ 1, /*lo*/ 2, 0); //  n − len ≤ 0
    assert_eq!(
        query_diff(&dbc, 0, 2, 4),
        -1,
        "i − len must compose to ≤ −1"
    );
}

#[test]
fn test_query_diff_composes_equality_and_lt() {
    // The cached-length chain: cap == len (both `≤ 0` directions) ∧ i < cap
    // ⟹ i < len. Keys: i=0, cap=1, len=2.
    let mut dbc = Dbc::new();
    edge(&mut dbc, /*hi*/ 1, /*lo*/ 2, 0); // cap − len ≤ 0
    edge(&mut dbc, /*hi*/ 2, /*lo*/ 1, 0); // len − cap ≤ 0  (⟹ cap == len)
    edge(&mut dbc, /*hi*/ 0, /*lo*/ 1, -1); // i − cap ≤ −1
    assert_eq!(
        query_diff(&dbc, 0, 2, 4),
        -1,
        "i − len must compose to ≤ −1"
    );
}

#[test]
fn test_query_diff_unconnected_pair_is_pos_inf() {
    let mut dbc = Dbc::new();
    edge(&mut dbc, 0, 1, -1);
    assert_eq!(
        query_diff(&dbc, 5, 6, 4),
        POS_INF,
        "no path ⟹ nothing proven"
    );
}

#[test]
fn test_query_diff_same_key_is_zero() {
    let dbc = Dbc::new();
    assert_eq!(query_diff(&dbc, 3, 3, 4), 0, "x − x ≤ 0");
}

#[test]
fn test_query_diff_hop_cap_only_raises_the_bound() {
    // A 2-edge chain needs ≥ 2 hops; capping at 1 must return a LOOSER
    // (larger) bound, never a wrong tighter one — soundness under capping.
    let mut dbc = Dbc::new();
    edge(&mut dbc, 0, 1, -1);
    edge(&mut dbc, 1, 2, -1);
    let full = query_diff(&dbc, 0, 2, 4);
    let capped = query_diff(&dbc, 0, 2, 1);
    assert_eq!(full, -2);
    assert!(
        capped >= full,
        "fewer hops must not tighten: {capped} < {full}"
    );
}

// ─────────────────────────────────────────────────────────────────
// Soundness grid: over a small DAG (edges only from lower to higher key
// ⟹ no cycle ⟹ shortest path well-defined), query_diff must EQUAL an
// independent brute-force all-paths minimum. A composition/sign bug in
// Bellman–Ford surfaces as a mismatch, not a hand-picked example.
// ─────────────────────────────────────────────────────────────────

/// Minimum weight over every path (≤ `hops` edges) from `src` to `dst`,
/// by exhaustive DFS — deliberately unlike the relaxation in `query_diff`.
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

// ─────────────────────────────────────────────────────────────────
// tighten / forget_keys / shifted_edges — the zone transfers, each
// cross-checked against the property it must preserve.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_tighten_keeps_the_smaller_bound() {
    let mut d = Dbc::new();
    edge(&mut d, 0, 1, 5);
    tighten(&mut d, DiffKey::new(0, 1), -1); // tighter → kept
    assert_eq!(d.get(&DiffKey::new(0, 1)).limit, -1);
    tighten(&mut d, DiffKey::new(0, 1), 3); // looser → ignored
    assert_eq!(d.get(&DiffKey::new(0, 1)).limit, -1);
}

#[test]
fn test_forget_keys_drops_edges_and_only_loosens() {
    // Chain 0−1≤−1, 1−2≤−1 ⟹ 0−2 composes to ≤ −2. Forget the middle key 1:
    // every edge naming it vanishes, and 0−2 can no longer be proven (⊤).
    let mut d = Dbc::new();
    edge(&mut d, 0, 1, -1);
    edge(&mut d, 1, 2, -1);
    assert_eq!(query_diff(&d, 0, 2, 4), -2);
    forget_keys(&mut d, &[1]);
    assert!(
        d.iter().all(|(k, _)| k.hi != 1 && k.lo != 1),
        "no surviving edge names a forgotten key"
    );
    assert_eq!(
        query_diff(&d, 0, 2, 4),
        POS_INF,
        "forgetting the bridge key only loosens: 0−2 no longer provable"
    );
}

#[test]
fn test_shifted_edges_model_self_increment() {
    // `i − n ≤ −1` (i < n). After `i := i + 1`, forget `i` then re-assert the
    // shifted edges: `i − n ≤ 0` (i ≤ n) and the reverse direction mirrors.
    let mut d = Dbc::new();
    edge(&mut d, 0, 2, -1); // i(0) − n(2) ≤ −1
    edge(&mut d, 2, 0, 3); //  n(2) − i(0) ≤ 3
    let shifted = shifted_edges(&d, 0, 1);
    forget_keys(&mut d, &[0]);
    for (dk, mb) in shifted {
        d.set(dk, mb);
    }
    assert_eq!(query_diff(&d, 0, 2, 4), 0, "i+1 − n ≤ 0  (was ≤ −1)");
    assert_eq!(query_diff(&d, 2, 0, 4), 2, "n − (i+1) ≤ 2  (was ≤ 3)");
}

#[test]
fn test_eliminate_key_preserves_the_transitive_bound_forget_loses() {
    // The sift chain `parent ≤ i ≤ len`, with the counter `i` = key 1 about to
    // be rebound. Chain 0−1≤−1 (parent < i), 1−2≤0 (i ≤ len). A plain forget of
    // `i` loses `parent − len`; elimination materialises it as a direct edge.
    let mut d = Dbc::new();
    edge(&mut d, 0, 1, -1); // parent(0) − i(1) ≤ −1
    edge(&mut d, 1, 2, 0); //  i(1) − len(2) ≤ 0
    assert_eq!(query_diff(&d, 0, 2, 4), -1, "parent − len composes to ≤ −1");
    eliminate_key(&mut d, 1);
    assert!(
        d.iter().all(|(k, _)| k.hi != 1 && k.lo != 1),
        "the eliminated key names no surviving edge"
    );
    assert_eq!(
        query_diff(&d, 0, 2, 4),
        -1,
        "parent − len survives elimination as a direct edge"
    );
}

#[test]
fn prop_eliminate_key_matches_forget_on_the_survivors_of_every_small_dag() {
    // Elimination is exact: over every 3-edge DAG spine, projecting out the
    // middle key must leave `query_diff` unchanged for every pair of surviving
    // keys, and leave no edge naming the eliminated key. Cross-checked against
    // the independent brute-force oracle so a composition/sign bug surfaces.
    const KEYS: u32 = 4;
    let spine: [(u32, u32); 3] = [(0, 1), (1, 2), (2, 3)];
    let weights: [i128; 4] = [-1, 0, 1, 2];
    let combos = weights.len().pow(spine.len() as u32);
    for victim in [1u32, 2u32] {
        for code in 0..combos {
            let mut c = code;
            let mut dbc = Dbc::new();
            let mut edges: Vec<(u32, u32, i128)> = Vec::new();
            for &(lo, hi) in &spine {
                let w = weights[c % weights.len()];
                c /= weights.len();
                edge(&mut dbc, hi, lo, w);
                edges.push((lo, hi, w));
            }
            eliminate_key(&mut dbc, victim);
            assert!(
                dbc.iter().all(|(k, _)| k.hi != victim && k.lo != victim),
                "no surviving edge names the eliminated key {victim}"
            );
            for lo in 0..KEYS {
                for hi in 0..KEYS {
                    if lo == victim || hi == victim {
                        continue;
                    }
                    // The eliminated system must answer every surviving-pair
                    // query exactly as the original DAG did (brute-force truth).
                    assert_eq!(
                        query_diff(&dbc, hi, lo, KEYS),
                        brute_min_path(&edges, lo, hi, KEYS),
                        "eliminating {victim} changed {hi}−{lo} over {edges:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn prop_query_diff_matches_brute_force_on_all_small_dags() {
    // Keys 0..4, each ordered pair (lo<hi) either absent or carrying a
    // weight from a small ladder. Enumerate every combination of a 3-edge
    // frame over a fixed DAG spine and cross-check every query.
    const KEYS: u32 = 4;
    let spine: [(u32, u32); 3] = [(0, 1), (1, 2), (2, 3)];
    let weights: [i128; 4] = [-1, 0, 1, 2];
    let combos = weights.len().pow(spine.len() as u32);
    for code in 0..combos {
        let mut c = code;
        let mut dbc = Dbc::new();
        let mut edges: Vec<(u32, u32, i128)> = Vec::new();
        for &(lo, hi) in &spine {
            let w = weights[c % weights.len()];
            c /= weights.len();
            edge(&mut dbc, hi, lo, w);
            edges.push((lo, hi, w));
        }
        for lo in 0..KEYS {
            for hi in 0..KEYS {
                let q = query_diff(&dbc, hi, lo, KEYS);
                let b = brute_min_path(&edges, lo, hi, KEYS);
                assert_eq!(
                    q, b,
                    "query_diff({hi}−{lo}) diverged from brute over {edges:?}"
                );
                // Soundness never depends on hop count matching: any cap is ≥ truth.
                assert!(
                    query_diff(&dbc, hi, lo, 1) >= b,
                    "capped query undershot the truth"
                );
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────
// The container-size floor mechanism — the exact compositions
// `hir_analyses::relational`'s `cs >= 0` base case relies on. Keys
// throughout: κ0 = 0, size = 1, cs = 2 (a container's ContainerSize).
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_floor_composes_size_le_k_and_cs_ge_zero_to_size_le_cs() {
    // κ0 − cs ≤ 0 (cs ≥ 0) plus size − κ0 ≤ k (size ≤ k) compose through κ0 to
    // size − cs ≤ k — the query the interprocedural entry-fact reads. Holds
    // for every k: an in-bounds `size = 0` (k = 0) gives `size ≤ cs`, a
    // literal `size = -3` gives `size < cs`, a large k gives the same loose k.
    for k in [-5_i128, -1, 0, 2, 7] {
        let mut d = Dbc::new();
        edge(&mut d, 0, 2, 0); // κ0 − cs ≤ 0  (cs ≥ 0)
        edge(&mut d, 1, 0, k); // size − κ0 ≤ k (size ≤ k)
        assert_eq!(
            query_diff(&d, 1, 2, 4),
            k,
            "size − cs must compose to ≤ {k}"
        );
    }
}

#[test]
fn test_floor_alone_proves_nothing_about_size() {
    // The floor is `cs ≥ 0` only: with no bound on `size`, `size − cs` stays
    // ⊤. The floor never fabricates `size ≤ cs` — it only *composes* with a
    // real upper bound on `size`. (The soundness of consuming it.)
    let mut d = Dbc::new();
    edge(&mut d, 0, 2, 0); // κ0 − cs ≤ 0 only
    assert_eq!(
        query_diff(&d, 1, 2, 4),
        POS_INF,
        "cs ≥ 0 alone bounds nothing"
    );
}

#[test]
fn test_floor_survives_a_container_append_shift() {
    // The `else add` branch of `if (size < cs) set else add`: the loop
    // invariant `size == cs` (both directions ≤ 0), then `add` shifts cs by
    // +1 (`cs := cs + 1`), so `size − cs' ≤ −1` — `size < cs'`, the fact the
    // join must keep.
    let mut d = Dbc::new();
    edge(&mut d, 1, 2, 0); // size − cs ≤ 0
    edge(&mut d, 2, 1, 0); // cs − size ≤ 0  (⟹ size == cs)
    let shifted = shifted_edges(&d, 2, 1); // cs := cs + 1
    forget_keys(&mut d, &[2]);
    for (dk, mb) in shifted {
        d.set(dk, mb);
    }
    assert_eq!(query_diff(&d, 1, 2, 4), -1, "size < cs' after the append");
}

#[test]
fn test_floor_reinjection_cannot_loosen_a_tighter_size_bound() {
    // Re-injecting the floor `cs ≥ 0` at every node must never clobber a
    // tighter `cs ≥ 3` (κ0 − cs ≤ −3) already proven from three appends.
    let mut d = Dbc::new();
    tighten(&mut d, DiffKey::new(0, 2), -3); // cs ≥ 3
    tighten(&mut d, DiffKey::new(0, 2), 0); // the floor, looser → ignored
    assert_eq!(
        d.get(&DiffKey::new(0, 2)).limit,
        -3,
        "the tighter cs bound survives"
    );
}

#[test]
fn test_floor_with_size_zero_gives_size_le_cs() {
    // A fresh `new C()` seeds `size == 0` (both κ0 directions ≤ 0). With the
    // floor `cs ≥ 0`, `size ≤ κ0 ≤ cs` ⟹ `size ≤ cs` — the invariant bootstrap.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, 0); // size − κ0 ≤ 0
    edge(&mut d, 0, 1, 0); // κ0 − size ≤ 0  (⟹ size == 0)
    edge(&mut d, 0, 2, 0); // κ0 − cs ≤ 0    (cs ≥ 0)
    assert_eq!(query_diff(&d, 1, 2, 4), 0, "size(0) ≤ cs");
}

// ─────────────────────────────────────────────────────────────────
// Zone-transfer edge cases — saturation, self-loops, hop boundaries,
// cycles: the arithmetic corners a difference domain must not trip on.
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_shifted_edges_saturate_not_wrap_near_the_top() {
    // A near-⊤ bound shifted up must saturate at ⊤, never wrap to a negative
    // (which would fabricate a tight bound out of an absent one).
    let mut d = Dbc::new();
    edge(&mut d, 0, 1, POS_INF - 2);
    let up = shifted_edges(&d, 0, 10); // hi == 0 ⟹ +10
    assert!(
        up.iter().all(|(_, mb)| mb.limit >= POS_INF - 2),
        "no wrap past the top"
    );
}

#[test]
fn test_shifted_edges_ignore_the_self_loop() {
    // A `key − key` edge is not a relation to another variable; the shift must
    // skip it (both endpoints are the shifted key).
    let mut d = Dbc::new();
    d.set(DiffKey::new(3, 3), MaxBound { limit: 0 });
    edge(&mut d, 3, 1, -1);
    let s = shifted_edges(&d, 3, 1);
    assert!(
        s.iter().all(|(dk, _)| !(dk.hi == 3 && dk.lo == 3)),
        "self-loop skipped"
    );
    assert_eq!(s.len(), 1, "only the real cross edge shifts");
}

#[test]
fn test_shifted_edges_negative_delta_models_a_decrement() {
    // `x := x − 1` (a `pop`/countdown): `x − y ≤ b` ⟹ `x − y ≤ b − 1`.
    let mut d = Dbc::new();
    edge(&mut d, 0, 1, 0); // x − y ≤ 0
    let s = shifted_edges(&d, 0, -1);
    forget_keys(&mut d, &[0]);
    for (dk, mb) in s {
        d.set(dk, mb);
    }
    assert_eq!(query_diff(&d, 0, 1, 4), -1, "x−1 − y ≤ −1");
}

#[test]
fn test_query_diff_more_hops_never_loosens_the_bound() {
    // The cap is a Bellman–Ford *iteration* count (each pass can propagate
    // several edges, depending on iteration order), so it is not an exact
    // edge boundary — but the sound property holds regardless: raising the cap
    // never returns a looser bound, and every cap stays ≥ the true (uncapped)
    // bound. A 3-edge chain 0 → 1 → 2 → 3.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, -1);
    edge(&mut d, 2, 1, -1);
    edge(&mut d, 3, 2, -1);
    let truth = query_diff(&d, 3, 0, 16);
    assert_eq!(truth, -3, "the full chain composes to −3");
    let mut prev = POS_INF;
    for cap in 0..8 {
        let q = query_diff(&d, 3, 0, cap);
        assert!(q >= truth, "cap {cap} undershot the truth {truth}");
        assert!(q <= prev, "raising the cap must not loosen: {q} > {prev}");
        prev = q;
    }
}

#[test]
fn test_query_diff_terminates_on_a_negative_cycle() {
    // Bellman–Ford over a negative cycle would loop forever unbounded; the
    // hop cap bounds it. The result is just *some* sound (≤ truth) bound —
    // what matters is termination, not a specific value.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, -1);
    edge(&mut d, 0, 1, -1); // 0 → 1 → 0 sums to −2 per lap
    let q = query_diff(&d, 1, 0, 8);
    assert!(
        q <= -1,
        "at least the direct edge; capped, so it terminates"
    );
}

#[test]
fn test_query_diff_bound_separates_a_proven_bound_from_an_unreached_pair() {
    // The nominal split: a composed chain is `Proven`, a pair no walk connects
    // is `Unproven`, and a key against itself is `Proven(0)` without a walk.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, -1);
    edge(&mut d, 2, 1, -1);
    assert_eq!(query_diff_bound(&d, 2, 0, 4), DiffBound::Proven(-2));
    assert_eq!(query_diff_bound(&d, 9, 0, 4), DiffBound::Unproven);
    assert_eq!(query_diff_bound(&d, 3, 3, 4), DiffBound::Proven(0));
}

#[test]
fn test_query_diff_bound_reports_a_bottom_edge_as_infeasible() {
    // `hi − lo ≤ −∞` is satisfiable by nothing, and it is storable: read as a
    // number it clears any limit it is compared against.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, NEG_INF);
    assert_eq!(query_diff_bound(&d, 1, 0, 4), DiffBound::Infeasible);
    assert_eq!(
        query_diff(&d, 1, 0, 4),
        NEG_INF,
        "the literal query still answers the graph as written — the two \
         contracts are deliberately different"
    );
}

#[test]
fn test_query_diff_bound_reports_a_negative_cycle_as_infeasible() {
    // `0 → 1 → 0` summing to −2 per lap says `0 ≤ −2`. Every extra round makes
    // the answer tighter, so as a number it proves whatever it is asked.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, -1);
    edge(&mut d, 0, 1, -1);
    assert_eq!(query_diff_bound(&d, 1, 0, 8), DiffBound::Infeasible);
    // A cycle that is merely a cycle stays a proof.
    let mut ok = Dbc::new();
    edge(&mut ok, 1, 0, -1);
    edge(&mut ok, 0, 1, 5);
    assert_eq!(query_diff_bound(&ok, 1, 0, 8), DiffBound::Proven(-1));
}

#[test]
fn test_forget_keys_empty_is_a_noop() {
    let mut d = Dbc::new();
    edge(&mut d, 0, 1, -1);
    forget_keys(&mut d, &[]);
    assert_eq!(
        d.get(&DiffKey::new(0, 1)).limit,
        -1,
        "forgetting nothing changes nothing"
    );
}

#[test]
fn test_tighten_to_pos_inf_is_a_noop() {
    // ⊤ is the absent bound; tightening toward it never overwrites a real one.
    let mut d = Dbc::new();
    edge(&mut d, 0, 1, 2);
    tighten(&mut d, DiffKey::new(0, 1), POS_INF);
    assert_eq!(
        d.get(&DiffKey::new(0, 1)).limit,
        2,
        "⊤ never loosens a proven bound"
    );
}

#[test]
fn prop_floor_grid_matches_brute_force_with_a_zero_anchor() {
    // The soundness grid, extended with a κ0 (key 0) floor edge into every
    // node: `κ0 − hi ≤ 0` (hi ≥ 0) for each hi ∈ 1..KEYS, on top of a random
    // 3-edge ladder. query_diff must still equal the brute-force all-paths
    // minimum — the floor composition is exercised across every query.
    const KEYS: u32 = 5;
    let spine: [(u32, u32); 3] = [(1, 2), (2, 3), (3, 4)];
    let weights: [i128; 3] = [-1, 0, 2];
    let combos = weights.len().pow(spine.len() as u32);
    for code in 0..combos {
        let mut c = code;
        let mut dbc = Dbc::new();
        let mut edges: Vec<(u32, u32, i128)> = Vec::new();
        for hi in 1..KEYS {
            edge(&mut dbc, 0, hi, 0); // κ0 − hi ≤ 0  (hi ≥ 0)
            edges.push((hi, 0, 0));
        }
        for &(lo, hi) in &spine {
            let w = weights[c % weights.len()];
            c /= weights.len();
            edge(&mut dbc, hi, lo, w);
            edges.push((lo, hi, w));
        }
        for lo in 0..KEYS {
            for hi in 0..KEYS {
                assert_eq!(
                    query_diff(&dbc, hi, lo, KEYS),
                    brute_min_path(&edges, lo, hi, KEYS),
                    "floor-grid query_diff({hi}−{lo}) diverged over {edges:?}"
                );
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────
// relax_from — the shared single-source engine. The whole-row answer
// must be indistinguishable from asking `query_diff` per pair, because
// `summarize` / `close_over` / `pin_pairs` all ride it for speed and MUST
// NOT trade precision for it.
// ─────────────────────────────────────────────────────────────────

/// A deterministic PRNG — a fixed seed keeps the sweep reproducible.
fn xorshift(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// Random sparse constraint graphs over `keys` keys, including cycles and
/// negative weights — deliberately not restricted to the DAG shape, so the
/// equivalence is checked where a naive "shortest path" intuition breaks.
fn random_graphs(count: usize, keys: u32) -> Vec<Dbc> {
    let mut seed: u64 = 0x243F6A8885A308D3;
    (0..count)
        .map(|_| {
            let mut d = Dbc::new();
            for hi in 0..keys {
                for lo in 0..keys {
                    if hi != lo && xorshift(&mut seed).is_multiple_of(4) {
                        let w = (xorshift(&mut seed) % 9) as i128 - 4; // −4..=4
                        edge(&mut d, hi, lo, w);
                    }
                }
            }
            d
        })
        .collect()
}

#[test]
fn test_relax_from_row_equals_per_pair_query_diff() {
    // The rewrite's correctness contract: one relaxation per SOURCE yields the
    // same bound for every target as one relaxation per PAIR did. A divergence
    // here means the O(K²)→O(K) change altered what the engine proves.
    const KEYS: u32 = 6;
    for d in random_graphs(200, KEYS) {
        for lo in 0..KEYS {
            let row = relax_from(&d, lo, 4);
            for hi in 0..KEYS {
                if hi == lo {
                    continue; // `query_diff` short-circuits its own source
                }
                assert_eq!(
                    row_bound(&row, hi),
                    query_diff(&d, hi, lo, 4),
                    "row({lo})[{hi}] diverged from query_diff over {:?}",
                    d.iter().collect::<Vec<_>>()
                );
            }
        }
    }
}

#[test]
fn test_relax_from_matches_the_brute_force_all_paths_minimum() {
    // Independent confirmation, against the exhaustive DFS oracle rather than
    // against `query_diff` (which shares the same relaxation code).
    const KEYS: u32 = 5;
    for d in random_graphs(120, KEYS) {
        let edges: Vec<(u32, u32, i128)> = d.iter().map(|(k, v)| (k.lo, k.hi, v.limit)).collect();
        for lo in 0..KEYS {
            let row = relax_from(&d, lo, 3);
            for hi in 0..KEYS {
                if hi == lo {
                    continue;
                }
                assert_eq!(
                    row_bound(&row, hi),
                    brute_min_path(&edges, lo, hi, 3),
                    "relax_from({lo})[{hi}] diverged from brute force over {edges:?}"
                );
            }
        }
    }
}

#[test]
fn test_summarize_equals_a_per_pair_query_diff_projection() {
    // `summarize` is the O(K²)→O(K) rewrite's biggest consumer (it backs
    // `close_over`, which runs at every CFG node). Pin it against the literal
    // per-pair projection it replaced.
    const KEYS: u32 = 6;
    let iface: Vec<u32> = (0..KEYS).collect();
    for d in random_graphs(200, KEYS) {
        let got = summarize(&d, &iface, 4);
        let mut want = Dbc::new();
        for &hi in &iface {
            for &lo in &iface {
                if hi == lo {
                    continue;
                }
                let c = query_diff(&d, hi, lo, 4);
                if c < POS_INF {
                    want.set(DiffKey::new(hi, lo), MaxBound { limit: c });
                }
            }
        }
        assert_eq!(
            got,
            want,
            "summarize diverged from the per-pair projection over {:?}",
            d.iter().collect::<Vec<_>>()
        );
    }
}

#[test]
fn test_relax_from_an_isolated_key_reaches_only_itself() {
    let mut d = Dbc::new();
    edge(&mut d, 1, 2, -1);
    let row = relax_from(&d, 9, 4);
    assert_eq!(row.get(9), Some(0), "the source is always at distance 0");
    assert_eq!(row_bound(&row, 1), POS_INF, "nothing else is reachable");
}

/// The relaxation as a scan of every edge each round, against a map of the
/// previous round's distances — the literal statement of the ≤ k-edge
/// contract, kept as the oracle the frontier walk is checked against.
fn reference_relax(dbc: &Dbc, lo: u32, max_hops: u32) -> (Vec<(u32, i128)>, BudgetUse) {
    let mut dist: std::collections::BTreeMap<u32, i128> = std::collections::BTreeMap::new();
    dist.insert(lo, 0);
    let mut budget = BudgetUse::Exhausted;
    for _ in 0..max_hops {
        let mut pending = Vec::new();
        for (edge, bound) in dbc.iter() {
            if let Some(&d_src) = dist.get(&edge.lo) {
                let cand = crate::interval::sat_add(d_src, bound.limit);
                if cand < dist.get(&edge.hi).copied().unwrap_or(POS_INF) {
                    pending.push((edge.hi, cand));
                }
            }
        }
        if pending.is_empty() {
            budget = BudgetUse::Converged;
            break;
        }
        for (v, d) in pending {
            if d < dist.get(&v).copied().unwrap_or(POS_INF) {
                dist.insert(v, d);
            }
        }
    }
    let improvable = dbc.iter().any(|(edge, bound)| {
        dist.get(&edge.lo).is_some_and(|&d_src| {
            crate::interval::sat_add(d_src, bound.limit)
                < dist.get(&edge.hi).copied().unwrap_or(POS_INF)
        })
    });
    // A walk that used every round is exhausted only if one more would still improve.
    if max_hops > 0 && !improvable {
        budget = BudgetUse::Converged;
    }
    (dist.into_iter().collect(), budget)
}

#[test]
fn test_relax_from_over_a_sparse_key_space_equals_the_full_edge_scan() {
    // Keys far apart take the sorted-search layout instead of the key-indexed
    // table; the rows must not notice which one was used.
    const KEYS: u32 = 5;
    const SPREAD: u32 = 5000;
    for d in random_graphs(80, KEYS) {
        let mut sparse = Dbc::new();
        for (k, v) in d.iter() {
            sparse.set(DiffKey::new(k.hi * SPREAD, k.lo * SPREAD), *v);
        }
        for lo in 0..KEYS {
            let (row, budget) = relax_from_traced(&sparse, lo * SPREAD, 4);
            assert_eq!(
                (row.iter().collect::<Vec<_>>(), budget),
                reference_relax(&sparse, lo * SPREAD, 4)
            );
        }
    }
}

#[test]
fn test_pin_pairs_mirroring_its_tightenings_equals_relaxing_the_store_afresh() {
    // `pin_pairs` keeps one graph in step with the edges it pins instead of
    // re-reading the store per row. Each row must still see every earlier row's
    // pins, so the result must be the literal loop over a freshly read store. A
    // pin is a shortcut, so it only changes a later row whose walk it brings
    // under the hop budget — hence the small budgets.
    const KEYS: u32 = 6;
    let all: Vec<u32> = (0..KEYS).collect();
    for d in random_graphs(200, KEYS) {
        for hops in 1..=4 {
            for (his, los) in [
                (&all[..3], &all[3..]),
                (&all[..], &all[..]),
                (&all[1..2], &all[..]),
            ] {
                let mut want = d.clone();
                for &lo in los {
                    let row = relax_from(&want, lo, hops);
                    for &hi in his {
                        let q = row_bound(&row, hi);
                        if hi != lo && q <= 0 {
                            tighten(&mut want, DiffKey::new(hi, lo), q);
                        }
                    }
                }
                let mut got = d.clone();
                pin_pairs(&mut got, his, los, hops);
                assert_eq!(
                    got,
                    want,
                    "hops={hops} his={his:?} los={los:?} over {:?}",
                    d.iter().collect::<Vec<_>>()
                );
            }
        }
    }
}

#[test]
fn test_relax_from_frontier_walk_equals_the_full_edge_scan_row_and_budget() {
    // Skipping a node whose distance did not move is exact only if the whole row
    // AND the stopping reason match the full scan, at every budget — including a
    // zero budget, an absent source, ⊥ edges and negative cycles.
    const KEYS: u32 = 7;
    let mut graphs = random_graphs(150, KEYS);
    let mut with_bottom = Dbc::new();
    edge(&mut with_bottom, 1, 0, NEG_INF);
    edge(&mut with_bottom, 2, 1, -1);
    edge(&mut with_bottom, 0, 2, 3);
    graphs.push(with_bottom);
    for d in &graphs {
        let graph = Graph::of(d);
        for lo in 0..=KEYS + 1 {
            for hops in 0..6 {
                let (row, budget) = relax_from_traced(d, lo, hops);
                let (want, want_budget) = reference_relax(d, lo, hops);
                assert_eq!(
                    row.iter().collect::<Vec<_>>(),
                    want,
                    "row({lo}, {hops}) over {:?}",
                    d.iter().collect::<Vec<_>>()
                );
                assert_eq!(budget, want_budget, "budget({lo}, {hops})");
                assert_eq!(graph.relax(lo, hops), (row, budget), "shared graph");
            }
        }
    }
}

#[test]
fn test_relax_from_respects_the_hop_cap() {
    // The cap only ever RAISES an answer (drops longer paths), never invents a
    // shorter one — the property the conservative reading depends on.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, -1);
    edge(&mut d, 2, 1, -1);
    edge(&mut d, 3, 2, -1);
    assert_eq!(row_bound(&relax_from(&d, 0, 1), 3), POS_INF);
    assert_eq!(row_bound(&relax_from(&d, 0, 2), 3), POS_INF);
    assert_eq!(row_bound(&relax_from(&d, 0, 3), 3), -3);
    // More budget can only keep or tighten, never loosen.
    for hops in 3..8 {
        assert!(row_bound(&relax_from(&d, 0, hops), 3) <= -3);
    }
}
