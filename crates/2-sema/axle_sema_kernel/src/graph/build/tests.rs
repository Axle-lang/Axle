//! Unit tests for [`StructuredBuilder`] — the frontier discipline and the wiring
//! that turns a described [`Shape`] into nodes and edges.
//!
//! What is pinned here: the two properties a bounds analysis rides the built
//! graph for — a **latch reaches the header from every node the body exits on**,
//! and a **jump targets the innermost loop's header** — plus the determinism of
//! the minted node numbering, which the analysis's own answer must not vary with.

use super::*;
use crate::dataflow::back_edge_targets;
use crate::error::KernelError;
use crate::graph::dominators::BlockId;
use crate::graph::structured::StructuredCfg;

use super::shape::LoopIds;

type B = StructuredBuilder<&'static str>;

/// Wire `stmt` from `f` and return the frontier that follows.
fn leaf(b: &mut B, f: &Frontier, payload: &'static str) -> Frontier {
    b.step(f, Shape::Leaf { payload })
        .expect("a leaf from a live frontier wires no caller-supplied id")
        .frontier()
}

/// The plan of a `while` loop, with the four nodes named after their role.
fn while_plan() -> LoopPlan<&'static str> {
    LoopPlan {
        header: "header",
        guard_true: "assume c",
        guard_false: "assume !c",
        exit_join: "join",
    }
}

#[test]
fn test_step_leaf_chains_each_node_to_the_one_before_it() {
    let mut b = B::new();
    let f = Frontier::entry();
    let f = leaf(&mut b, &f, "a");
    let f = leaf(&mut b, &f, "b");
    assert_eq!(b.record_exits(&f), ExitRecording::Recorded);
    let g = b.finish();
    assert_eq!(g.nodes(), &["a", "b"]);
    assert_eq!(g.preds(), &[Vec::<usize>::new(), vec![0]]);
    assert_eq!(g.exits(), &[1]);
    assert_eq!(g.entry(), Some(BlockId(0)));
}

#[test]
fn test_empty_builder_finishes_into_an_inert_graph() {
    let g = B::new().finish();
    assert_eq!(g.node_count(), 0);
    assert_eq!(g.entry(), None);
    assert!(g.preds().is_empty());
    assert!(g.exits().is_empty());
    assert!(g.widen_at().is_empty());
}

#[test]
fn test_a_break_reaches_the_join_without_passing_the_guard_false_node() {
    // THE soundness property of the loop shape. A `break` leaves with the guard
    // still TRUE; routing it through the node that assumes the guard false would
    // put `¬c` on a path where `c` held, and a check elided on that basis has no
    // bound behind it.
    let mut b = B::new();
    let opening = b
        .open_loop(&Frontier::entry(), while_plan())
        .expect("the entry frontier is live");
    let body = leaf(&mut b, &opening.body, "body");
    let after_break = b
        .step(&body, Shape::Jump(Jump::Break))
        .expect("inside a loop")
        .frontier();
    assert!(after_break.is_dead(), "a break terminates its block");
    let after = b
        .close_loop_with(opening.handle, &Frontier::dead())
        .expect("the depth is unchanged");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let g = b.finish();

    let body_id = 4;
    let guard_false = 1;
    let join = 2;
    assert_eq!(g.nodes()[body_id], "body");
    assert!(
        g.preds()[join].contains(&body_id),
        "the break edges straight to the join"
    );
    assert!(
        !g.preds()[guard_false].contains(&body_id),
        "the break must NOT inherit the guard-false assumption"
    );
}

#[test]
fn test_close_loop_wires_the_latch_so_the_header_is_a_widening_point() {
    let mut b = B::new();
    let opening = b
        .open_loop(&Frontier::entry(), while_plan())
        .expect("the entry frontier is live");
    let body = leaf(&mut b, &opening.body, "body");
    let after = b
        .close_loop_with(opening.handle, &body)
        .expect("the depth is unchanged");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let g = b.finish();

    let header = 0;
    let body_id = 4;
    assert!(
        g.preds()[header].contains(&body_id),
        "the latch edge closes the cycle"
    );
    assert!(g.widen_at()[header], "the header is a widening point");
}

#[test]
fn test_the_latch_leaves_from_the_frontier_close_loop_is_handed() {
    // A counted loop's step: the body falls through to an **update** node the
    // caller wires after it, and the latch must leave from *that* node, not from
    // the body's tail. Wiring the body instead gives the header a back edge that
    // re-tests a counter the update never moved, so a bound the update
    // re-establishes each round reads as broken on the retest — and a check is
    // kept that should have elided.
    let mut b = B::new();
    let init = leaf(&mut b, &Frontier::entry(), "init");
    let opening = b
        .open_loop(&init, while_plan())
        .expect("the init frontier is live");
    let body = leaf(&mut b, &opening.body, "body");
    let update = leaf(&mut b, &body, "update");
    let after = b
        .close_loop_with(opening.handle, &update)
        .expect("the depth is unchanged");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let g = b.finish();

    let (init_id, header, body_id, update_id) = (0, 1, 5, 6);
    assert_eq!(g.nodes()[update_id], "update");
    assert_eq!(
        g.preds()[update_id],
        vec![body_id],
        "the update runs exactly once per completed body"
    );
    assert!(
        g.preds()[header].contains(&update_id),
        "the latch leaves from the update, not the body tail"
    );
    assert!(
        !g.preds()[header].contains(&body_id),
        "the body must not reach the header directly — the update stands between"
    );
    assert!(
        g.preds()[header].contains(&init_id),
        "the init still enters the header"
    );
}

#[test]
fn test_the_latch_reaches_the_header_from_every_node_of_a_multi_node_tail() {
    // A loop body ending in an `if` / `else`: the walker mints no join node, so
    // the body exits as two nodes and the latch leaves from both. One dropped arm
    // is a missing predecessor — hence a missing `meet`, and a **must**-analysis
    // reads fewer merges as *more* proven.
    let mut b = B::new();
    let opening = b
        .open_loop(&Frontier::entry(), while_plan())
        .expect("the entry frontier is live");
    let arms = b
        .open_branch(&opening.body, "cond")
        .expect("the body frontier is live");
    let then_tail = leaf(&mut b, &arms.then_arm, "then");
    let else_tail = leaf(&mut b, &arms.else_arm, "else");
    let tail = Frontier::union(&[then_tail, else_tail]);
    let after = b
        .close_loop_with(opening.handle, &tail)
        .expect("the depth is unchanged");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let g = b.finish();

    let (header, then_id, else_id) = (0, 5, 6);
    assert_eq!(g.nodes()[then_id], "then");
    assert_eq!(g.nodes()[else_id], "else");
    assert!(g.preds()[header].contains(&then_id), "the then-arm latches");
    assert!(g.preds()[header].contains(&else_id), "the else-arm latches");
}

#[test]
fn test_driving_the_same_shape_twice_yields_an_identical_graph() {
    // The node numbering and the predecessor order are the graph a downstream
    // solver reads; two builds of one source must produce the same one, or an
    // analysis's answer — and the elision it stamps — varies run to run. Pinned
    // by rebuilding the same nested shape and comparing the whole graph.
    let build = || {
        let mut b = B::new();
        let pre = leaf(&mut b, &Frontier::entry(), "pre");
        let opening = b
            .open_loop(&pre, while_plan())
            .expect("the pre frontier is live");
        let body = leaf(&mut b, &opening.body, "body");
        let after = b
            .close_loop_with(opening.handle, &body)
            .expect("the depth is unchanged");
        assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
        b.finish()
    };
    let (first, second) = (build(), build());
    assert_eq!(first.nodes(), second.nodes());
    assert_eq!(first.preds(), second.preds());
    assert_eq!(first.exits(), second.exits());
    assert_eq!(first.widen_at(), second.widen_at());
}

#[test]
fn test_widen_at_marks_the_headers_the_structural_edge_test_cannot_separate() {
    // The exit join is numbered before the body, so a `break` gives it a
    // predecessor numbered above it — indistinguishable from a latch by the
    // "some predecessor is numbered at or above me" test. Deriving the widening
    // points from the frames the builder opened keeps the join out of the set.
    let mut b = B::new();
    let opening = b
        .open_loop(&Frontier::entry(), while_plan())
        .expect("the entry frontier is live");
    let body = leaf(&mut b, &opening.body, "body");
    b.step(&body, Shape::Jump(Jump::Break))
        .expect("inside a loop");
    let after = b
        .close_loop_with(opening.handle, &Frontier::dead())
        .expect("the depth is unchanged");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let g = b.finish();

    let join = 2;
    let structural = back_edge_targets(g.preds());
    assert!(
        structural[join],
        "the edge numbering alone cannot tell the break apart from a latch"
    );
    assert!(
        !g.widen_at()[join],
        "the join is not a loop header, so it is not widened"
    );
    assert_eq!(g.headers(), &[0]);
}

#[test]
fn test_continue_targets_the_innermost_loop_and_the_stack_unwinds() {
    let mut b = B::new();
    let outer = b.open_loop(&Frontier::entry(), while_plan()).expect("live");
    assert_eq!(b.loop_depth(), 1);
    let inner = b.open_loop(&outer.body, while_plan()).expect("live");
    assert_eq!(b.loop_depth(), 2);
    let deep = leaf(&mut b, &inner.body, "deep");
    b.step(&deep, Shape::Jump(Jump::Continue))
        .expect("inside a loop");
    let inner_header = inner
        .handle
        .ids
        .expect("a reachable loop mints its nodes")
        .header;
    let after_inner = b
        .close_loop_with(inner.handle, &Frontier::dead())
        .expect("the depth matches");
    assert_eq!(b.loop_depth(), 1);
    let after_outer = b
        .close_loop_with(outer.handle, &after_inner)
        .expect("the depth matches");
    assert_eq!(b.record_exits(&after_outer), ExitRecording::Recorded);
    let g = b.finish();

    let deep_id = 8;
    assert_eq!(g.nodes()[deep_id], "deep");
    assert!(
        g.preds()[inner_header].contains(&deep_id),
        "the continue re-enters the innermost header"
    );
    assert!(!g.preds()[0].contains(&deep_id), "not the outer header");
}

#[test]
fn test_a_jump_outside_any_loop_is_reported_and_wires_nothing() {
    let mut b = B::new();
    let f = leaf(&mut b, &Frontier::entry(), "stmt");
    assert_eq!(
        b.step(&f, Shape::Jump(Jump::Break)).err(),
        Some(KernelError::JumpOutsideLoop { jump: Jump::Break })
    );
    let g = b.finish();
    assert_eq!(g.preds(), &[Vec::<usize>::new()]);
}

#[test]
fn test_a_jump_outside_a_loop_is_reported_even_in_unreachable_code() {
    // Whether a `break` has a loop to leave is a property of the source, not of
    // whether that source runs — so the check does not depend on reachability.
    let mut b = B::new();
    assert_eq!(
        b.step(&Frontier::dead(), Shape::Jump(Jump::Continue)).err(),
        Some(KernelError::JumpOutsideLoop {
            jump: Jump::Continue
        })
    );
}

#[test]
fn test_unreachable_code_mints_no_node() {
    // A node with no predecessors is read by every forward solver as the
    // function entry. Minting one for dead code would assert the entry facts on
    // a path nothing takes, and carry them forward from there.
    let mut b = B::new();
    let live = leaf(&mut b, &Frontier::entry(), "live");
    let dead = b
        .step(&live, Shape::Terminator { payload: "return" })
        .expect("live")
        .frontier();
    assert!(dead.is_dead());
    let still_dead = leaf(&mut b, &dead, "after the return");
    assert!(still_dead.is_dead());
    let g = b.finish();
    assert_eq!(
        g.node_count(),
        2,
        "the unreachable statement minted nothing"
    );
    assert_eq!(g.exits(), &[1], "the terminator recorded itself");
}

#[test]
fn test_an_unreachable_loop_mints_nothing_and_still_closes() {
    // The handle composes in unreachable code, so a caller writes one path.
    let mut b = B::new();
    let opening = b
        .open_loop(&Frontier::dead(), while_plan())
        .expect("an unreachable loop is not an error");
    assert!(opening.body.is_dead());
    assert_eq!(b.loop_depth(), 0, "no frame was pushed");
    let body = leaf(&mut b, &opening.body, "body");
    let after = b
        .close_loop_with(opening.handle, &body)
        .expect("the depth is unchanged");
    assert!(after.is_dead());
    assert_eq!(b.finish().node_count(), 0);
}

#[test]
fn test_closing_a_loop_at_the_wrong_depth_is_refused_before_anything_is_wired() {
    // A construct inside the body that leaked a frame would leave every later
    // `break` pointing at the wrong loop. The handle carries the depth so the
    // mismatch is a refusal, not a discipline.
    let mut b = B::new();
    let outer = b.open_loop(&Frontier::entry(), while_plan()).expect("live");
    let inner = b.open_loop(&outer.body, while_plan()).expect("live");
    let outer_header = outer.handle.ids.expect("reachable").header;
    let inner_header = inner.handle.ids.expect("reachable").header;
    assert_eq!(
        b.close_loop_with(outer.handle, &Frontier::at(inner_header))
            .err(),
        Some(KernelError::LoopFrameMismatch {
            expected_depth: 1,
            actual_depth: 2
        })
    );
    let g = b.finish();
    assert!(
        !g.preds()[outer_header].contains(&inner_header),
        "the refused close wired no latch"
    );
}

#[test]
fn test_close_branch_joins_only_the_arms_that_fall_through() {
    // `if (c) { return; } else { s }` — the join has one real predecessor.
    let mut b = B::new();
    let arms = b
        .open_branch(&Frontier::entry(), "cond")
        .expect("the entry frontier is live");
    let then_tail = b
        .step(&arms.then_arm, Shape::Terminator { payload: "return" })
        .expect("live")
        .frontier();
    let else_tail = leaf(&mut b, &arms.else_arm, "s");
    let after = b
        .close_branch(&[then_tail, else_tail], "join")
        .expect("one arm falls through");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let g = b.finish();
    assert_eq!(g.nodes(), &["cond", "return", "s", "join"]);
    assert_eq!(g.preds()[3], vec![2], "only the falling-through arm joins");
}

#[test]
fn test_close_branch_with_every_arm_dead_mints_no_join() {
    let mut b = B::new();
    let arms = b.open_branch(&Frontier::entry(), "cond").expect("live");
    let t = b
        .step(&arms.then_arm, Shape::Terminator { payload: "return" })
        .expect("live")
        .frontier();
    let e = b
        .step(&arms.else_arm, Shape::Terminator { payload: "throw" })
        .expect("live")
        .frontier();
    let after = b.close_branch(&[t, e], "join").expect("both arms are dead");
    assert!(after.is_dead(), "nothing falls out of the branch");
    assert_eq!(b.finish().node_count(), 3, "the join was not minted");
}

#[test]
fn test_inline_branch_joins_both_assumption_nodes() {
    let mut b = B::new();
    let after = b
        .step(
            &Frontier::entry(),
            Shape::Branch {
                cond: "cond",
                then_arm: Some("assume c"),
                else_arm: Some("assume !c"),
            },
        )
        .expect("live")
        .frontier();
    assert_eq!(after.nodes(), &[1, 2]);
    let tail = leaf(&mut b, &after, "merge");
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let g = b.finish();
    assert_eq!(g.preds()[3], vec![1, 2]);
}

#[test]
fn test_inline_branch_with_an_armless_side_continues_from_the_condition() {
    let mut b = B::new();
    let after = b
        .step(
            &Frontier::entry(),
            Shape::Branch {
                cond: "cond",
                then_arm: Some("assume c"),
                else_arm: None,
            },
        )
        .expect("live")
        .frontier();
    assert_eq!(
        after.nodes(),
        &[1, 0],
        "the armless side falls through the condition itself"
    );
}

#[test]
fn test_the_raw_exit_recorder_accepts_an_id_the_driver_cannot_produce() {
    // The gap the driver closes, stated as a difference. `StructuredCfg` takes
    // exit ids from the caller and records whatever it is told; a fabricated id
    // survives into `exits()`, where a postcondition walk then indexes it. The
    // driver never takes an id, so its exits are minted nodes by construction.
    let mut raw: StructuredCfg<&str> = StructuredCfg::new();
    raw.push("only", &[]).expect("no predecessors");
    raw.record_exit(999);
    assert_eq!(
        raw.exits(),
        &[999],
        "the raw recorder stores an id that names no node"
    );

    let mut b = B::new();
    let f = leaf(&mut b, &Frontier::entry(), "only");
    assert_eq!(b.record_exits(&f), ExitRecording::Recorded);
    let g = b.finish();
    let count = g.node_count();
    assert!(
        g.exits().iter().all(|&e| e < count),
        "a driven exit is always a node: {:?}",
        g.exits()
    );
}

/// Assemble a nest of loops and branches of the given depth, so a whole family
/// of shapes is checked rather than one hand-picked graph.
fn nested(depth: usize, with_break: bool) -> BuiltCfg<&'static str> {
    let mut b = B::new();
    let mut frontier = Frontier::entry();
    let mut handles = Vec::new();
    for _ in 0..depth {
        let opening = b.open_loop(&frontier, while_plan()).expect("live");
        frontier = opening.body;
        handles.push(opening.handle);
        let arms = b.open_branch(&frontier, "cond").expect("live");
        let t = leaf(&mut b, &arms.then_arm, "then");
        let e = if with_break {
            b.step(&arms.else_arm, Shape::Jump(Jump::Break))
                .expect("inside a loop")
                .frontier()
        } else {
            leaf(&mut b, &arms.else_arm, "else")
        };
        frontier = b.close_branch(&[t, e], "join").expect("an arm survives");
    }
    while let Some(h) = handles.pop() {
        frontier = b.close_loop_with(h, &frontier).expect("depths match");
    }
    assert_eq!(b.record_exits(&frontier), ExitRecording::Recorded);
    b.finish()
}

#[test]
fn prop_every_predecessor_is_in_range_and_only_the_entry_lacks_one() {
    // The two structural claims `BuiltCfg` makes, checked over a family of
    // shapes. The counter forbids a vacuous sweep: a property quantified over
    // an empty set holds for the wrong reason.
    let mut graphs = 0;
    let mut nodes_checked = 0;
    for depth in 0..4 {
        for with_break in [false, true] {
            let g = nested(depth, with_break);
            graphs += 1;
            let n = g.node_count();
            for (node, ps) in g.preds().iter().enumerate() {
                nodes_checked += 1;
                for &p in ps {
                    assert!(p < n, "predecessor {p} of node {node} is out of range");
                }
                assert!(
                    node == 0 || !ps.is_empty(),
                    "node {node} has no predecessor yet is not the entry — it \
                     would be seeded with the function's entry state"
                );
            }
        }
    }
    assert_eq!(graphs, 8, "every shape in the family was built");
    assert!(nodes_checked > 0, "the sweep visited at least one node");
}

#[test]
fn prop_every_cycle_passes_through_a_widening_point() {
    // Termination of a widening fixpoint rests on this: a cycle with no
    // widening point on it can ascend forever.
    let mut cycles_seen = 0;
    for depth in 1..4 {
        for with_break in [false, true] {
            let g = nested(depth, with_break);
            let widen = g.widen_at();
            let succ = g.succ();
            for start in (0..g.node_count()).filter(|&n| !widen[n]) {
                assert!(
                    !returns_to_self_avoiding(start, &succ, &widen),
                    "a cycle through node {start} avoids every widening point"
                );
            }
            // The nest genuinely contains cycles, or the sweep above holds for
            // the wrong reason: count the back edges it is meant to cover.
            let latches = g
                .preds()
                .iter()
                .enumerate()
                .filter(|(node, ps)| ps.iter().any(|&p| p >= *node))
                .count();
            assert!(latches > 0, "the nest has at least one back edge");
            cycles_seen += latches;
        }
    }
    assert!(cycles_seen > 0, "the sweep saw at least one cycle");
}

/// `true` when a path of length ≥ 1 leads from `start` back to `start` without
/// passing through a node flagged in `avoid`.
fn returns_to_self_avoiding(start: usize, succ: &[Vec<usize>], avoid: &[bool]) -> bool {
    let allowed = |n: usize| !avoid.get(n).copied().unwrap_or(true);
    let mut stack: Vec<usize> = succ
        .get(start)
        .into_iter()
        .flatten()
        .copied()
        .filter(|&s| s == start || allowed(s))
        .collect();
    let mut seen = vec![false; succ.len()];
    while let Some(n) = stack.pop() {
        if n == start {
            return true;
        }
        match seen.get_mut(n) {
            Some(slot) if !*slot => *slot = true,
            _ => continue,
        }
        for &s in succ.get(n).into_iter().flatten() {
            if s == start || allowed(s) {
                stack.push(s);
            }
        }
    }
    false
}

/// A handle reusing the depth of the open loop but naming a different frame:
/// the only way to reach a same-depth mismatch, since the public handle is
/// consumed by its own close.
#[test]
fn test_closing_with_a_forged_handle_at_the_open_depth_is_refused_and_keeps_the_frame() {
    let mut b = B::new();
    let opening = b.open_loop(&Frontier::entry(), while_plan()).expect("live");
    let live = opening
        .handle
        .ids
        .expect("a reachable loop mints its nodes");
    let forged = LoopHandle {
        ids: Some(LoopIds {
            header: live.header,
            exit_join: live.exit_join + 1,
        }),
        depth: 1,
    };
    assert_eq!(
        b.close_loop_with(forged, &Frontier::dead()).err(),
        Some(KernelError::LoopFrameMismatch {
            expected_depth: 1,
            actual_depth: 1
        })
    );
    assert_eq!(
        b.loop_depth(),
        1,
        "the refused close must not pop the open frame"
    );
    assert!(
        b.close_loop_with(opening.handle, &Frontier::dead()).is_ok(),
        "the genuine loop still closes"
    );
}

/// The header of a loop opened at the entry is minted from the entry frontier,
/// and the latch later gives it a predecessor; it must stay recorded as a seed.
#[test]
fn test_a_header_opened_at_the_entry_stays_a_seed_after_its_latch_is_wired() {
    let mut b = B::new();
    let opening = b.open_loop(&Frontier::entry(), while_plan()).expect("live");
    let body = leaf(&mut b, &opening.body, "body");
    let after = b
        .close_loop_with(opening.handle, &body)
        .expect("depth matches");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let g = b.finish();
    assert!(
        g.preds()[0].contains(&4),
        "the latch gives the header a predecessor"
    );
    assert_eq!(g.seeds(), &[0], "control still enters at the header");
    assert_eq!(g.entry_seeded(), vec![true, false, false, false, false]);
}

#[test]
fn test_open_branch_from_unreachable_code_mints_no_condition_node() {
    let mut b = B::new();
    let arms = b
        .open_branch(&Frontier::dead(), "cond")
        .expect("an unreachable branch is not an error");
    assert!(arms.then_arm.is_dead());
    assert!(arms.else_arm.is_dead());
    assert_eq!(b.node_count(), 0, "no node is minted in dead code");
}

#[test]
fn test_inline_branch_from_unreachable_code_terminates_and_mints_nothing() {
    let mut b = B::new();
    let step = b
        .step(
            &Frontier::dead(),
            Shape::Branch {
                cond: "cond",
                then_arm: Some("assume c"),
                else_arm: Some("assume !c"),
            },
        )
        .expect("an unreachable branch is not an error");
    assert!(matches!(step, Step::Terminated));
    assert_eq!(b.node_count(), 0);
}

#[test]
fn test_terminator_from_unreachable_code_records_no_exit() {
    let mut b = B::new();
    let step = b
        .step(&Frontier::dead(), Shape::Terminator { payload: "return" })
        .expect("an unreachable terminator is not an error");
    assert!(matches!(step, Step::Terminated));
    let g = b.finish();
    assert_eq!(g.node_count(), 0);
    assert!(
        g.exits().is_empty(),
        "a return that never runs is not an exit"
    );
}

/// Both arms of an inline branch that carry no node of their own continue from
/// the condition, so the join is the condition alone and no node is added.
#[test]
fn test_inline_branch_with_no_arm_nodes_continues_from_the_condition_alone() {
    let mut b = B::new();
    let after = b
        .step(
            &Frontier::entry(),
            Shape::Branch {
                cond: "cond",
                then_arm: None,
                else_arm: None,
            },
        )
        .expect("live")
        .frontier();
    assert!(!after.is_dead());
    assert_eq!(after.nodes(), &[0]);
    assert_eq!(b.node_count(), 1);
}

#[test]
fn test_a_break_from_a_two_node_frontier_edges_every_node_to_the_join() {
    // A break after a branch: both arms reach it, and each must edge the join.
    let mut b = B::new();
    let opening = b.open_loop(&Frontier::entry(), while_plan()).expect("live");
    let arms = b.open_branch(&opening.body, "cond").expect("live");
    let then_tail = leaf(&mut b, &arms.then_arm, "then");
    let else_tail = leaf(&mut b, &arms.else_arm, "else");
    let tail = Frontier::union(&[then_tail, else_tail]);
    b.step(&tail, Shape::Jump(Jump::Break))
        .expect("inside a loop");
    let after = b
        .close_loop_with(opening.handle, &Frontier::dead())
        .expect("depth matches");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let g = b.finish();

    let (then_id, else_id, exit_join) = (5, 6, 2);
    assert_eq!(g.nodes()[exit_join], "join");
    assert!(
        g.preds()[exit_join].contains(&then_id),
        "the then-arm breaks"
    );
    assert!(
        g.preds()[exit_join].contains(&else_id),
        "the else-arm breaks"
    );
}

/// Reddens if the frame is popped before the latch is validated: the refused
/// close would leave the depth one lower than the handle recorded.
#[test]
fn test_close_loop_with_a_tail_naming_no_node_is_refused_and_keeps_the_frame() {
    let mut b = B::new();
    let opening = b.open_loop(&Frontier::entry(), while_plan()).expect("live");
    let depth_before = b.loop_depth();
    assert!(b
        .close_loop_with(opening.handle, &Frontier::at(99))
        .is_err());
    assert_eq!(b.loop_depth(), depth_before, "the refusal changed nothing");
}

/// Reddens if a union drops the entry arrival: the join would not be a seed and
/// a must-analysis would lose the facts that hold on entry.
#[test]
fn test_a_join_of_the_entry_and_a_node_is_seeded() {
    let mut b = B::new();
    let node = leaf(&mut b, &Frontier::entry(), "a");
    let tails = [Frontier::entry(), node];
    let join = b.close_branch(&tails, "join").expect("live");
    let g = b.finish();
    let joined = *join.nodes().first().expect("the join was minted");
    assert!(g.seeds().contains(&joined), "entry facts reach the join");
}

/// Reddens if an out-of-range tail is forwarded into the exit list.
#[test]
fn test_record_exits_naming_no_node_is_refused_and_leaves_exits_in_range() {
    let mut b = B::new();
    let tail = leaf(&mut b, &Frontier::entry(), "a");
    assert!(b.record_exits(&Frontier::at(99)).is_refused());
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let g = b.finish();
    assert!(g.exits().iter().all(|&e| e < g.node_count()));
    assert_eq!(g.exits(), &[0]);
}

/// Reddens if the tail door answers `Recorded` for a tail naming no node, or
/// records nothing for one that does.
#[test]
fn test_record_exits_answers_with_the_refusal_as_a_value() {
    let mut b = B::new();
    let tail = leaf(&mut b, &Frontier::entry(), "a");
    assert_eq!(b.record_exits(&Frontier::at(99)), ExitRecording::Refused);
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    assert_eq!(b.finish().exits(), &[0]);
}
