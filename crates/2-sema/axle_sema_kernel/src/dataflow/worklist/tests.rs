use std::cell::Cell;
use std::collections::HashSet;

use super::*;
use crate::dataflow;
use crate::dataflow::{forward_dataflow_widened, grow_fixpoint, WidenedSolve};
use crate::graph::build::{ExitRecording, Frontier, LoopPlan, Shape, StructuredBuilder};
use crate::graph::structured::Jump;

/// A bounded counter lattice: ⊥ = 0, ⊤ = [`CAP`], join = max, height = `CAP`.
/// Small enough that a whole solve can be reasoned about by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Count(u32);

const CAP: u32 = 4;

impl Lattice for Count {
    fn bottom() -> Self {
        Count(0)
    }
    fn top() -> Self {
        Count(CAP)
    }
    fn join(&self, other: &Self) -> Self {
        Count(self.0.max(other.0))
    }
    fn le(&self, other: &Self) -> bool {
        self.0 <= other.0
    }
    fn widen(&self, other: &Self) -> Self {
        if other.0 > self.0 {
            Count(CAP)
        } else {
            *self
        }
    }
}

/// The join of a merge's incoming states, ignoring which edge each came on.
fn join_all(_node: usize, pairs: &[(usize, Count)]) -> Count {
    pairs
        .iter()
        .fold(Count::bottom(), |acc, (_, s)| acc.join(s))
}

/// Widening: any loosening jumps straight to ⊤.
fn widen_to_top(_node: usize, prev: &Count, cand: &Count) -> Count {
    prev.widen(cand)
}

fn spec(height: u32, cap: Option<u32>) -> FixpointSpec {
    FixpointSpec {
        lattice_height: height,
        latency_cap: cap,
        widen_delay: 1000,
    }
}

/// A straight line of `len` statements.
fn chain(len: usize) -> BuiltCfg<&'static str> {
    let mut b: StructuredBuilder<&'static str> = StructuredBuilder::new();
    let mut f = Frontier::entry();
    for _ in 0..len {
        f = b
            .step(&f, Shape::Leaf { payload: "stmt" })
            .expect("a live frontier")
            .frontier();
    }
    assert_eq!(b.record_exits(&f), ExitRecording::Recorded);
    b.finish()
}

/// A statement, then a `while` loop whose body is one statement.
fn statement_then_loop() -> BuiltCfg<&'static str> {
    let mut b: StructuredBuilder<&'static str> = StructuredBuilder::new();
    let f = b
        .step(&Frontier::entry(), Shape::Leaf { payload: "pre" })
        .expect("live")
        .frontier();
    let opening = b
        .open_loop(
            &f,
            LoopPlan {
                header: "header",
                guard_true: "assume c",
                guard_false: "assume !c",
                exit_join: "join",
            },
        )
        .expect("live");
    let body = b
        .step(&opening.body, Shape::Leaf { payload: "body" })
        .expect("live")
        .frontier();
    let after = b
        .close_loop_with(opening.handle, &body)
        .expect("depths match");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    b.finish()
}

#[test]
fn test_solve_forward_on_a_chain_carries_the_entry_state_to_every_node() {
    let g = chain(4);
    let plan = ForwardPlan {
        entry: Count(2),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| *s,
        spec: spec(CAP, None),
    };
    let out = solve_forward(&g, &plan)
        .trusted()
        .expect("a monotone solve over a finite lattice converges");
    assert_eq!(out, vec![Count(2); 4]);
}

#[test]
fn test_solve_forward_on_an_empty_graph_converges_without_a_single_transfer() {
    let g = chain(0);
    let plan = ForwardPlan {
        entry: Count(1),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, _s: &Count| Count(CAP),
        spec: spec(CAP, None),
    };
    let solved = solve_forward(&g, &plan);
    assert_eq!(solved.rounds(), 0);
    assert_eq!(solved.trusted(), Some(Vec::new()));
}

#[test]
fn test_solve_forward_keeps_the_entry_facts_at_a_header_the_latch_gave_a_predecessor() {
    // The header of `pre; while (c) { body }` has two predecessors once the
    // latch is wired, so "no predecessors means the entry" would not fire — and
    // the entry facts would be dropped exactly where a loop invariant needs
    // them.
    let g = statement_then_loop();
    let plan = ForwardPlan {
        entry: Count(3),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| *s,
        spec: spec(CAP, None),
    };
    let out = solve_forward(&g, &plan).trusted().expect("converges");
    assert!(
        out.iter().all(|c| *c == Count(3)),
        "the entry facts reach every node: {out:?}"
    );
}

#[test]
fn test_solve_forward_capped_is_its_own_outcome_and_is_not_handed_back() {
    // A truncated ascent is not an over-approximation of anything: the nodes
    // still queued hold values their predecessors have outgrown.
    let g = chain(5);
    let plan = ForwardPlan {
        entry: Count(1),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| *s,
        spec: spec(CAP, Some(2)),
    };
    let solved = solve_forward(&g, &plan);
    match &solved {
        Solved::Capped { rounds, budget, .. } => {
            assert_eq!(*budget, 2);
            assert_eq!(*rounds, 2);
        }
        other => panic!("expected a capped solve, got {other:?}"),
    }
    assert!(
        solved.trusted().is_none(),
        "a capped state must not be readable"
    );
}

#[test]
fn test_solve_forward_reports_a_descending_transfer_rather_than_running_out_of_budget() {
    // The failure a single `converged` bit cannot express. The budget here is
    // ample; what goes wrong is the caller's transfer, and saying so is the
    // difference between "raise the cap" and "fix the transfer".
    let g = statement_then_loop();
    let calls = Cell::new(0u32);
    let body = 5;
    let plan = ForwardPlan {
        entry: Count(1),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |node: usize, s: &Count| {
            if node != body {
                return *s;
            }
            let seen = calls.get();
            calls.set(seen + 1);
            // Climbs once, then falls back — a descent no ascending chain
            // argument covers.
            if seen == 0 {
                Count(2)
            } else {
                Count(1)
            }
        },
        spec: spec(CAP, None),
    };
    assert_eq!(
        g.nodes()[body],
        "body",
        "the body is where the transfer flips"
    );
    match solve_forward(&g, &plan) {
        Solved::NonMonotone { node, .. } => assert_eq!(node, body),
        other => panic!("expected a monotonicity violation, got {other:?}"),
    }
}

#[test]
fn test_require_maps_each_untrusted_outcome_to_its_own_refusal() {
    let converged: Solved<u8> = Solved::Converged {
        state: 7,
        rounds: 3,
    };
    assert_eq!(converged.require(), Ok(7));

    let capped: Solved<u8> = Solved::Capped {
        state: 7,
        rounds: 4,
        budget: 4,
    };
    assert_eq!(
        capped.require(),
        Err(KernelError::NotConverged {
            rounds: 4,
            budget: 4
        })
    );

    let descended: Solved<u8> = Solved::NonMonotone { node: 2, round: 9 };
    assert_eq!(
        descended.require(),
        Err(KernelError::NonMonotone { node: 2, round: 9 })
    );
}

#[test]
fn test_budget_is_the_lattice_bound_and_a_cap_only_ever_lowers_it() {
    let uncapped = FixpointSpec {
        lattice_height: 3,
        latency_cap: None,
        widen_delay: 0,
    };
    let ten_chain = GraphSize {
        nodes: 10,
        edges: 9,
    };
    assert_eq!(uncapped.budget(ten_chain), 10 + 3 * 9 + 1);

    let capped = FixpointSpec {
        lattice_height: 3,
        latency_cap: Some(7),
        widen_delay: 0,
    };
    assert_eq!(capped.budget(ten_chain), 7);

    let generous = FixpointSpec {
        lattice_height: 3,
        latency_cap: Some(u32::MAX),
        widen_delay: 0,
    };
    assert_eq!(
        generous.budget(ten_chain),
        38,
        "a cap above the bound leaves the bound in place"
    );
}

#[test]
fn test_budget_of_a_height_zero_lattice_still_admits_one_pass_over_the_graph() {
    // A one-element lattice: nothing can ascend, but every node must still be
    // evaluated once or its out-state is never computed at all.
    let flat = FixpointSpec {
        lattice_height: 0,
        latency_cap: None,
        widen_delay: 0,
    };
    assert_eq!(flat.budget(GraphSize { nodes: 6, edges: 5 }), 7);

    let g = chain(6);
    let plan = ForwardPlan {
        entry: Count(0),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| *s,
        spec: flat,
    };
    assert_eq!(solve_forward(&g, &plan).trusted(), Some(vec![Count(0); 6]));
}

#[test]
fn test_budget_saturates_instead_of_wrapping_on_an_enormous_graph() {
    let enormous = FixpointSpec {
        lattice_height: u32::MAX,
        latency_cap: None,
        widen_delay: 0,
    };
    let everything = GraphSize {
        nodes: usize::MAX,
        edges: usize::MAX,
    };
    assert_eq!(enormous.budget(everything), u32::MAX);
}

#[test]
fn prop_worklist_and_round_based_solvers_agree_on_the_same_graph() {
    // Two independent solves of the same problem: the worklist recomputes only
    // what a change reached, the round-based one recomputes everything. A
    // monotone transfer has one least fixpoint, so they must land on it
    // together.
    let mut compared = 0;
    let mut nodes_compared = 0;
    for len in [1usize, 2, 5] {
        for entry in [0u32, 1, CAP] {
            let g = chain(len);
            let step = |node: usize, s: &Count| Count((s.0 + (node as u32 % 2)).min(CAP));
            let plan = ForwardPlan {
                entry: Count(entry),
                init: Count::bottom(),
                meet: join_all,
                widen: widen_to_top,
                transfer: step,
                spec: spec(CAP, None),
            };
            let worklist = solve_forward(&g, &plan).trusted().expect("converges");
            let rounds = forward_dataflow_widened(WidenedSolve {
                preds: g.preds(),
                entry: Count(entry),
                init: Count::bottom(),
                widen_at: &g.widen_at(),
                widen_delay: 1000,
                meet: |_, pairs: &[(usize, &Count)]| {
                    pairs
                        .iter()
                        .fold(Count::bottom(), |acc, &(_, s)| acc.join(s))
                },
                widen: widen_to_top,
                transfer: |node, s: Count| step(node, &s),
                max_iters: 1000,
            });
            assert!(rounds.converged, "the reference solve must converge too");
            assert_eq!(worklist, rounds.state, "len={len} entry={entry}");
            compared += 1;
            nodes_compared += len;
        }
    }
    assert_eq!(compared, 9, "every combination in the family was solved");
    assert!(nodes_compared > 0, "the comparison covered real nodes");
}

#[test]
fn test_propagate_bounded_ignores_an_id_outside_the_universe() {
    // The unbounded propagation follows whatever it is handed; this one cannot
    // leave the universe it was given.
    let mask = propagate_bounded(3, [0u32], |n| if n == 0 { vec![1, 99] } else { vec![] });
    assert_eq!(mask, vec![true, true, false]);
}

#[test]
fn test_propagate_bounded_terminates_against_a_relation_that_invents_ids_forever() {
    // A successor relation with no fixed point at all. Termination here is the
    // engine's, not the caller's.
    let mask = propagate_bounded(4, [0u32], |n| {
        vec![n.wrapping_add(1), n.wrapping_mul(7) + 3]
    });
    assert_eq!(mask, vec![true, true, true, true]);
}

#[test]
fn test_propagate_bounded_with_no_seed_never_calls_the_relation() {
    let calls = Cell::new(0u32);
    let mask = propagate_bounded(3, [], |_| {
        calls.set(calls.get() + 1);
        Vec::<u32>::new()
    });
    assert_eq!(mask, vec![false; 3]);
    assert_eq!(calls.get(), 0);
}

#[test]
fn test_propagate_bounded_over_an_empty_universe_marks_nothing() {
    let mask = propagate_bounded(0, [0u32, 5], |_| vec![1u32]);
    assert!(mask.is_empty());
}

#[test]
fn test_grow_worklist_closes_a_transitive_chain_like_the_rescanning_loop() {
    // 0 admits unconditionally; each later id admits once its predecessor is in.
    // Declared in reverse so nothing is admitted on first sight and the
    // dependency edges are what drives the closure.
    let candidates = [3u32, 2, 1, 0];
    let admits = |c: u32, set: &HashSet<u32>| c == 0 || set.contains(&(c - 1));
    let deps = |c: u32| if c == 0 { vec![] } else { vec![c - 1] };
    let by_worklist = grow_worklist(&candidates, deps, admits);
    let by_rescan = grow_fixpoint(&candidates, admits);
    assert_eq!(by_worklist, by_rescan);
    assert_eq!(by_worklist.len(), 4);
}

#[test]
fn test_grow_worklist_with_no_candidates_never_calls_the_predicate() {
    let calls = Cell::new(0u32);
    let set = grow_worklist(
        &[],
        |_| Vec::<u32>::new(),
        |_, _| {
            calls.set(calls.get() + 1);
            true
        },
    );
    assert!(set.is_empty());
    assert_eq!(calls.get(), 0);
}

#[test]
fn test_grow_worklist_that_admits_nothing_yields_the_empty_set() {
    let set = grow_worklist(&[0u32, 1, 2], |c| vec![c], |_, _| false);
    assert!(set.is_empty());
}

#[test]
fn test_an_under_declared_dependency_drops_an_element_the_rescanning_loop_finds() {
    // The direction the doc names. `2` depends on `1`, but says it depends on
    // nothing, so it is never re-tested after `1` enters — and a taint that
    // exists to reject has just lost a member.
    let candidates = [2u32, 1, 0];
    let admits = |c: u32, set: &HashSet<u32>| c == 0 || set.contains(&(c - 1));
    let deps = |c: u32| if c == 0 { vec![] } else { vec![c - 1] };
    let honest = grow_worklist(&candidates, deps, admits);
    let silent = grow_worklist(&candidates, |_| Vec::<u32>::new(), admits);
    assert_eq!(honest, grow_fixpoint(&candidates, admits));
    assert!(
        silent.len() < honest.len(),
        "an omitted dependency edge costs a member: {silent:?} against {honest:?}"
    );
}

#[test]
fn prop_grow_worklist_matches_the_rescanning_loop_over_declared_dependency_graphs() {
    // Every dependency relation on 4 candidates where `c` may depend on any
    // earlier id, cross-checked against the loop that rescans everything.
    // Declared in reverse so no candidate is admitted on first sight.
    let candidates = [3u32, 2, 1, 0];
    let mut compared = 0;
    let mut nonempty_results = 0;
    for mask in 0u32..(1 << 6) {
        // Bit k selects the k-th of the six (dependent, dependency) pairs.
        let pairs = [(1u32, 0u32), (2, 0), (2, 1), (3, 0), (3, 1), (3, 2)];
        let deps = move |c: u32| -> Vec<u32> {
            let mut on = Vec::new();
            for (k, &(dependent, dependency)) in pairs.iter().enumerate() {
                if dependent == c && mask & (1u32 << k) != 0 {
                    on.push(dependency);
                }
            }
            on
        };
        let admits = |c: u32, set: &HashSet<u32>| c == 0 || deps(c).iter().all(|d| set.contains(d));
        let by_worklist = grow_worklist(&candidates, deps, admits);
        let by_rescan = grow_fixpoint(&candidates, admits);
        assert_eq!(by_worklist, by_rescan, "mask={mask}");
        compared += 1;
        if !by_worklist.is_empty() {
            nonempty_results += 1;
        }
    }
    assert_eq!(
        compared, 64,
        "every dependency graph in the family was checked"
    );
    assert!(
        nonempty_results > 0,
        "at least one graph produced a non-empty set, so the comparison is not vacuous"
    );
}

/// A body whose **first** construct is a loop: the header is where control
/// enters the graph *and* the target of the latch, so its predecessor list
/// does not say it is an entry.
fn loop_first() -> BuiltCfg<&'static str> {
    let mut b: StructuredBuilder<&'static str> = StructuredBuilder::new();
    let opening = b
        .open_loop(
            &Frontier::entry(),
            LoopPlan {
                header: "header",
                guard_true: "assume c",
                guard_false: "assume !c",
                exit_join: "join",
            },
        )
        .expect("live");
    let body = b
        .step(&opening.body, Shape::Leaf { payload: "body" })
        .expect("live")
        .frontier();
    let after = b
        .close_loop_with(opening.handle, &body)
        .expect("depths match");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    b.finish()
}

/// The index of the single node carrying `payload`.
fn node_at(g: &BuiltCfg<&'static str>, payload: &str) -> usize {
    g.nodes()
        .iter()
        .position(|n| *n == payload)
        .expect("the builder recorded this payload")
}

#[test]
fn test_arriving_at_reads_the_entry_seed_the_adjacency_does_not_carry() {
    // The header is a seed with a latch predecessor, and the latch carries a
    // state strictly below the entry facts. Reading the merge off the
    // predecessor list alone therefore loses the entry facts at exactly the
    // node a loop invariant is proven at.
    let g = loop_first();
    let header = node_at(&g, "header");
    let body = node_at(&g, "body");
    let plan = ForwardPlan {
        entry: Count(3),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        // The body resets the state — a constant transfer, monotone, so the
        // solve is well-formed and the latch carries ⊥ rather than the header's
        // own value.
        transfer: move |node: usize, s: &Count| if node == body { Count(0) } else { *s },
        spec: spec(CAP, None),
    };
    let out = solve_forward(&g, &plan).trusted().expect("converges");

    assert_eq!(
        arriving_at(&g, &plan, &out, header),
        Count(3),
        "the entry facts must reach the header the latch gave a predecessor"
    );
    assert_eq!(
        dataflow::in_state(g.preds(), &out, &plan.entry, header),
        Count(0),
        "the adjacency-only reading is the one that loses them — the reason \
         a consumer must not re-derive this merge"
    );
}

/// An unbounded-height counter lattice: ⊥ = 0, ⊤ = `u64::MAX`, join = max,
/// widen = a loosening bound jumps straight to ⊤. Its height is far larger than
/// any small graph's budget, so an unclamped counter loop cannot converge by
/// ascent alone — the widening is what terminates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tall(u64);

impl Lattice for Tall {
    fn bottom() -> Self {
        Tall(0)
    }
    fn top() -> Self {
        Tall(u64::MAX)
    }
    fn join(&self, other: &Self) -> Self {
        Tall(self.0.max(other.0))
    }
    fn le(&self, other: &Self) -> bool {
        self.0 <= other.0
    }
    fn widen(&self, other: &Self) -> Self {
        if other.0 > self.0 {
            Tall(u64::MAX)
        } else {
            *self
        }
    }
}

fn join_all_tall(_node: usize, pairs: &[(usize, Tall)]) -> Tall {
    pairs.iter().fold(Tall::bottom(), |acc, (_, s)| acc.join(s))
}

fn widen_tall(_node: usize, prev: &Tall, cand: &Tall) -> Tall {
    prev.widen(cand)
}

/// A loop body that increments the running value without a ceiling, so the
/// header's state climbs without bound.
fn climbing_transfer(body: usize) -> impl Fn(usize, &Tall) -> Tall + Copy {
    move |node: usize, s: &Tall| {
        if node == body {
            Tall(s.0.saturating_add(1))
        } else {
            *s
        }
    }
}

#[test]
fn test_solve_forward_widening_terminates_an_unbounded_counter_loop() {
    // The worklist's widening branch. Widening fires only where `widen_at` holds
    // and the visit count has passed `widen_delay`; with the delay lifted at a
    // loop header, an unclamped counter — which caps the plain solve at the
    // lattice-height budget — jumps its loosening bound to ⊤ and converges under
    // that same budget.
    let g = statement_then_loop();
    let header = node_at(&g, "header");
    let body = node_at(&g, "body");
    let spec = |widen_delay: u32| FixpointSpec {
        lattice_height: 4,
        latency_cap: Some(64),
        widen_delay,
    };

    match solve_forward(
        &g,
        &ForwardPlan {
            entry: Tall(0),
            init: Tall::bottom(),
            meet: join_all_tall,
            widen: widen_tall,
            transfer: climbing_transfer(body),
            spec: spec(1000),
        },
    ) {
        Solved::Capped { .. } => {}
        other => panic!("an unclamped counter must cap without widening, got {other:?}"),
    }

    let out = solve_forward(
        &g,
        &ForwardPlan {
            entry: Tall(0),
            init: Tall::bottom(),
            meet: join_all_tall,
            widen: widen_tall,
            transfer: climbing_transfer(body),
            spec: spec(0),
        },
    )
    .trusted()
    .expect("widening forces the loosening chain to stabilise");
    assert_eq!(
        out[header],
        Tall(u64::MAX),
        "the unbounded counter widens to ⊤ at the header"
    );
    assert_eq!(out[body], Tall(u64::MAX));
}

#[test]
fn test_solve_forward_applies_widening_only_past_the_delay() {
    // The `visited > widen_delay` gate. A delay past the budget means the widen
    // closure is never consulted and the solve caps; a zero delay lets it fire.
    // A gate read as `>=` or dropped altogether would call the closure in the
    // first case, which the counter here observes.
    let g = statement_then_loop();
    let body = node_at(&g, "body");

    let delayed = Cell::new(0u32);
    let plan_delayed = ForwardPlan {
        entry: Tall(0),
        init: Tall::bottom(),
        meet: join_all_tall,
        widen: |node: usize, prev: &Tall, cand: &Tall| {
            delayed.set(delayed.get() + 1);
            widen_tall(node, prev, cand)
        },
        transfer: climbing_transfer(body),
        spec: FixpointSpec {
            lattice_height: 4,
            latency_cap: Some(64),
            widen_delay: 1000,
        },
    };
    match solve_forward(&g, &plan_delayed) {
        Solved::Capped { .. } => {}
        other => panic!("expected a capped solve, got {other:?}"),
    }
    assert_eq!(
        delayed.get(),
        0,
        "a widening delayed past the budget is never consulted"
    );

    let fired = Cell::new(0u32);
    let plan_now = ForwardPlan {
        entry: Tall(0),
        init: Tall::bottom(),
        meet: join_all_tall,
        widen: |node: usize, prev: &Tall, cand: &Tall| {
            fired.set(fired.get() + 1);
            widen_tall(node, prev, cand)
        },
        transfer: climbing_transfer(body),
        spec: FixpointSpec {
            lattice_height: 4,
            latency_cap: Some(64),
            widen_delay: 0,
        },
    };
    assert!(solve_forward(&g, &plan_now).trusted().is_some());
    assert!(fired.get() > 0, "a zero delay lets the widening fire");
}

#[test]
fn test_arriving_at_agrees_with_the_adjacency_reading_where_both_are_defined() {
    // On a plain chain the two questions coincide, so the helper is not a
    // different answer — it is the same one, asked where the adjacency alone
    // cannot give it.
    let g = chain(4);
    let plan = ForwardPlan {
        entry: Count(2),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| *s,
        spec: spec(CAP, None),
    };
    let out = solve_forward(&g, &plan).trusted().expect("converges");
    for node in 0..g.node_count() {
        assert_eq!(
            arriving_at(&g, &plan, &out, node),
            dataflow::in_state(g.preds(), &out, &plan.entry, node),
            "node {node}"
        );
    }
}

#[test]
fn test_solve_forward_refuses_a_widening_that_falls_below_the_state_it_widens() {
    // A widening must over-approximate the join. This one returns a state below
    // the header's own, and the ascent check refuses it in every build profile.
    let g = statement_then_loop();
    let header = node_at(&g, "header");
    let plan = ForwardPlan {
        entry: Tall(5),
        init: Tall::bottom(),
        meet: join_all_tall,
        widen: |_node: usize, _prev: &Tall, _cand: &Tall| Tall(0),
        transfer: |_node: usize, s: &Tall| *s,
        spec: FixpointSpec {
            lattice_height: 4,
            latency_cap: Some(64),
            widen_delay: 1,
        },
    };
    match solve_forward(&g, &plan) {
        Solved::NonMonotone { node, .. } => assert_eq!(node, header),
        other => panic!("expected the ascent check to refuse the widening, got {other:?}"),
    }
}

#[test]
fn test_solve_forward_confines_widening_to_loop_headers() {
    // Widening is a loop-header device: on a loop-free graph it is never
    // consulted, even with a zero delay and every node visited.
    let g = chain(4);
    let calls = Cell::new(0u32);
    let plan = ForwardPlan {
        entry: Count(2),
        init: Count::bottom(),
        meet: join_all,
        widen: |node: usize, prev: &Count, cand: &Count| {
            calls.set(calls.get() + 1);
            widen_to_top(node, prev, cand)
        },
        transfer: |_node: usize, s: &Count| *s,
        spec: FixpointSpec {
            lattice_height: CAP,
            latency_cap: None,
            widen_delay: 0,
        },
    };
    assert!(solve_forward(&g, &plan).trusted().is_some());
    assert_eq!(calls.get(), 0, "no loop header, so no widening");
}

#[test]
fn test_solve_forward_capped_at_zero_rounds_returns_the_initial_state() {
    // A zero cap refuses the first re-evaluation, so no transfer runs and the
    // state is still the seed.
    let g = chain(3);
    let plan = ForwardPlan {
        entry: Count(2),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| *s,
        spec: spec(CAP, Some(0)),
    };
    match solve_forward(&g, &plan) {
        Solved::Capped {
            state,
            rounds,
            budget,
        } => {
            assert_eq!(rounds, 0);
            assert_eq!(budget, 0);
            assert_eq!(state, vec![Count::bottom(); 3], "no transfer ran");
        }
        other => panic!("expected a capped solve, got {other:?}"),
    }
}

/// A loop whose body continues from one arm and latches from the other, so the
/// header has three predecessors. The graph's budget is derived from its edges
/// as well as its nodes, and an uncapped solve over it must converge.
#[test]
fn test_solve_forward_converges_uncapped_over_a_loop_with_a_continue() {
    let mut b: StructuredBuilder<&'static str> = StructuredBuilder::new();
    let opening = b
        .open_loop(
            &Frontier::entry(),
            LoopPlan {
                header: "header",
                guard_true: "assume c",
                guard_false: "assume !c",
                exit_join: "join",
            },
        )
        .expect("live");
    let arms = b.open_branch(&opening.body, "cond").expect("live");
    let then_tail = b
        .step(&arms.then_arm, Shape::Leaf { payload: "then" })
        .expect("live")
        .frontier();
    b.step(&then_tail, Shape::Jump(Jump::Continue))
        .expect("inside a loop");
    let else_tail = b
        .step(&arms.else_arm, Shape::Leaf { payload: "else" })
        .expect("live")
        .frontier();
    let after = b
        .close_loop_with(opening.handle, &else_tail)
        .expect("depths match");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let g = b.finish();
    assert!(g.edge_count() > g.node_count(), "fan-in outnumbers nodes");

    let plan = ForwardPlan {
        entry: Count(0),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| Count((s.0 + 1).min(CAP)),
        spec: spec(CAP, None),
    };
    assert!(solve_forward(&g, &plan).trusted().is_some());
}

#[test]
fn test_solve_forward_visits_each_node_once_when_nothing_moves() {
    // Every node is queued once at the start; when no state changes, the solve
    // spends exactly one re-evaluation per node.
    let g = chain(4);
    let plan = ForwardPlan {
        entry: Count(0),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| *s,
        spec: spec(CAP, None),
    };
    let solved = solve_forward(&g, &plan);
    assert_eq!(solved.rounds(), 4);
    assert_eq!(solved.trusted(), Some(vec![Count(0); 4]));
}

#[test]
fn test_solve_forward_cap_is_exact_at_the_rounds_a_chain_needs() {
    // Carrying a value down a three-node chain takes exactly three
    // re-evaluations: a cap of three converges and a cap of two refuses.
    let g = chain(3);
    let exact = ForwardPlan {
        entry: Count(2),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| *s,
        spec: spec(CAP, Some(3)),
    };
    assert_eq!(solve_forward(&g, &exact).trusted(), Some(vec![Count(2); 3]));
    let short = ForwardPlan {
        entry: Count(2),
        init: Count::bottom(),
        meet: join_all,
        widen: widen_to_top,
        transfer: |_node: usize, s: &Count| *s,
        spec: spec(CAP, Some(2)),
    };
    assert!(
        solve_forward(&g, &short).trusted().is_none(),
        "two re-evaluations are one short"
    );
}
