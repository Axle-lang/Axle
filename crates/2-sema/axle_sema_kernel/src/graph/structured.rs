//! Structured control flow — the loop-frame, jump-target and exit discipline
//! every builder that lowers structured source (`if` / `while` / `break` /
//! `continue` / `return`) into a [`CfgGraph`] repeats.
//!
//! [`CfgGraph`] holds the edges; it does not know that node 7 is a loop header
//! whose `break`s must land on node 9. That bookkeeping — a stack of enclosing
//! loops, the set of terminating nodes, wiring the latch back to the header — is
//! identical for every such builder, and getting one piece of it wrong is a
//! *soundness* bug rather than a missed optimisation. So it lives here, tested,
//! instead of being re-derived per analysis.
//!
//! # The frontier discipline
//!
//! A structured builder threads a **frontier**: the set of nodes control could
//! be at after the construct just built. A statement consumes the incoming
//! frontier and returns a new one; a terminator (`return`, `throw`, `break`,
//! `continue`) returns the **empty** frontier, because nothing flows past it.
//! [`StructuredCfg`] owns the two frontier operations that are easy to get
//! wrong:
//!
//! - [`jump`](StructuredCfg::jump) — edge a frontier at an enclosing loop's
//!   header (`continue`) or exit join (`break`), and report when there is no
//!   enclosing loop rather than silently dropping the edge.
//! - [`close_loop`](StructuredCfg::close_loop) — wire the body's exit frontier
//!   back to the header, the back edge that makes the header a widening point.
//!
//! # Why `break` needs a join node distinct from the guard-false node
//!
//! The load-bearing subtlety, and the reason this is a kernel primitive. A
//! `while (c)` loop leaves by two routes: falling out when `c` is false, and
//! `break`ing while `c` is still **true**. If both landed on the same node, the
//! state after the loop would carry the assumption `¬c` on a path where `c`
//! held — a fact the analysis never proved, and downstream that is an elided
//! check with no bound behind it. So the exit *join* is its own node, the
//! guard-false assumption sits on a node **before** it, and `break` edges target
//! the join directly, bypassing the assumption.
//! [`open_loop`](StructuredCfg::open_loop) takes the two node ids separately to
//! make that shape explicit at the call site.
//!
//! Language-agnostic (L0, R-09): node ids are bare `usize` and the payload `N`
//! is a caller generic — the kernel never learns what a node contains.

use crate::graph::cfg::{CfgError, CfgGraph};

/// The two jump targets an enclosing loop offers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LoopFrame {
    /// Where `continue` lands — the loop header, re-evaluating the guard.
    pub header: usize,
    /// Where `break` lands — the exit **join**, deliberately *not* the
    /// guard-false node (see the module docs).
    pub exit_join: usize,
}

/// Which enclosing-loop target a jump names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Jump {
    /// `break` — leave the loop, landing on the exit join.
    Break,
    /// `continue` — re-enter the loop, landing on the header.
    Continue,
}

/// A jump with no enclosing loop — malformed input the caller must reject
/// (a structured builder's usual response is to bail the whole function, which
/// keeps every check).
#[derive(Debug, PartialEq, Eq)]
pub struct NoEnclosingLoop {
    /// The jump that had no target.
    pub jump: Jump,
}

/// A [`CfgGraph`] plus the structured-lowering bookkeeping: the enclosing-loop
/// stack and the terminating-node set.
pub struct StructuredCfg<N> {
    graph: CfgGraph<N>,
    /// The enclosing loops, innermost last. A jump reads the last frame.
    loops: Vec<LoopFrame>,
    /// Nodes with no successor — every `return` / `throw` and the body's
    /// fallthrough tail. A postcondition must hold at each of these.
    exits: Vec<usize>,
}

impl<N> Default for StructuredCfg<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<N> StructuredCfg<N> {
    /// An empty builder.
    pub fn new() -> Self {
        StructuredCfg {
            graph: CfgGraph::new(),
            loops: Vec::new(),
            exits: Vec::new(),
        }
    }

    /// Append a node carrying `payload`, with in-edges from `preds`; returns its
    /// index. Delegates to [`CfgGraph::push`].
    pub fn push(&mut self, payload: N, preds: &[usize]) -> usize {
        self.graph.push(payload, preds)
    }

    /// Add an extra in-edge `from → node`.
    ///
    /// # Errors
    /// [`CfgError::EdgeNodeOutOfRange`] when `node` has not been pushed.
    pub fn add_edge(&mut self, from: usize, node: usize) -> Result<(), CfgError> {
        self.graph.add_edge(from, node)
    }

    /// Enter a loop whose `continue` target is `header` and whose `break` target
    /// is `exit_join`.
    ///
    /// The two are separate parameters on purpose: `exit_join` must **not** be
    /// the guard-false node, or a `break` would inherit the loop guard's
    /// negation on a path where the guard held (see the module docs).
    pub fn open_loop(&mut self, header: usize, exit_join: usize) {
        self.loops.push(LoopFrame { header, exit_join });
    }

    /// Leave the innermost loop, returning its frame (`None` outside any loop).
    ///
    /// Call this **after** the body is built and **before**
    /// [`close_loop`](Self::close_loop) wires the back edge, so a jump inside a
    /// nested construct built later cannot target a loop that has ended.
    pub fn close_frame(&mut self) -> Option<LoopFrame> {
        self.loops.pop()
    }

    /// The innermost enclosing loop, or `None` at the top level.
    pub fn innermost_loop(&self) -> Option<LoopFrame> {
        self.loops.last().copied()
    }

    /// How deeply loops are currently nested.
    pub fn loop_depth(&self) -> usize {
        self.loops.len()
    }

    /// Edge every node in `frontier` to the innermost loop's `break` / `continue`
    /// target, and return the frontier that follows — always **empty**, since a
    /// jump terminates its block.
    ///
    /// # Errors
    /// [`NoEnclosingLoop`] when there is no enclosing loop. The graph is left
    /// untouched, so a caller that bails loses nothing.
    pub fn jump(&mut self, jump: Jump, frontier: &[usize]) -> Result<Vec<usize>, NoEnclosingLoop> {
        let Some(frame) = self.loops.last().copied() else {
            return Err(NoEnclosingLoop { jump });
        };
        let target = match jump {
            Jump::Break => frame.exit_join,
            Jump::Continue => frame.header,
        };
        for &from in frontier {
            // `target` came from a `push`, so it is in range by construction;
            // an out-of-range edge would mean the caller fabricated an id.
            let _ = self.graph.add_edge(from, target);
        }
        Ok(Vec::new())
    }

    /// Wire a loop's back edge: every node in the body's exit frontier flows to
    /// `header`, so the header guard is re-proven each iteration and a body
    /// write's kill is visible in the next round's header in-state.
    ///
    /// This is also what makes `header` a **back-edge target**, which
    /// [`crate::dataflow::back_edge_targets`] detects structurally and
    /// [`crate::dataflow::forward_dataflow_widened`] widens at.
    pub fn close_loop(&mut self, header: usize, body_exits: &[usize]) {
        for &from in body_exits {
            let _ = self.graph.add_edge(from, header);
        }
    }

    /// Record `node` as a terminating node — a `return` / `throw`, or the body's
    /// fallthrough tail. Recording the same node twice is harmless but
    /// pointless; [`exits`](Self::exits) is deduplicated.
    pub fn record_exit(&mut self, node: usize) {
        if !self.exits.contains(&node) {
            self.exits.push(node);
        }
    }

    /// Record every node in `frontier` as a terminating node — the shape a
    /// builder uses for the whole body's fallthrough tail.
    pub fn record_exits(&mut self, frontier: &[usize]) {
        for &n in frontier {
            self.record_exit(n);
        }
    }

    /// The terminating nodes, in the order first recorded. A postcondition
    /// (a class invariant, a summary) must hold at each.
    pub fn exits(&self) -> &[usize] {
        &self.exits
    }

    /// The predecessor lists, ready to feed [`crate::dataflow::forward_dataflow`].
    pub fn preds(&self) -> &[Vec<usize>] {
        self.graph.preds()
    }

    /// The per-node payloads, index-aligned with [`preds`](Self::preds).
    pub fn nodes(&self) -> &[N] {
        self.graph.nodes()
    }

    /// Mutable access to the per-node payloads, for a builder that fills a
    /// node's descriptor after pushing it.
    pub fn nodes_mut(&mut self) -> &mut [N] {
        self.graph.nodes_mut()
    }

    /// The number of nodes so far (the index the next [`push`](Self::push)
    /// returns).
    pub fn node_count(&self) -> usize {
        self.graph.node_count()
    }

    /// The underlying graph, for the queries [`CfgGraph`] already answers
    /// (successors, …).
    pub fn graph(&self) -> &CfgGraph<N> {
        &self.graph
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataflow::back_edge_targets;

    /// Build `while (c) { body }` the way a structured lowering does, returning
    /// `(header, guard_false, exit_join, body, cfg)`.
    fn while_loop() -> (usize, usize, usize, usize, StructuredCfg<&'static str>) {
        let mut cfg = StructuredCfg::new();
        let entry = cfg.push("entry", &[]);
        let header = cfg.push("header", &[entry]);
        let guard_false = cfg.push("assume !c", &[header]);
        let exit_join = cfg.push("join", &[guard_false]);
        cfg.open_loop(header, exit_join);
        let guard_true = cfg.push("assume c", &[header]);
        let body = cfg.push("body", &[guard_true]);
        (header, guard_false, exit_join, body, cfg)
    }

    #[test]
    fn test_break_bypasses_the_guard_false_node_so_it_carries_no_false_guard() {
        // THE soundness property. A `break` leaves with the guard still TRUE, so
        // its edge must reach the join WITHOUT passing through the node that
        // assumes the guard false — otherwise the post-loop state carries `¬c`
        // on a path where `c` held, and a check elided on that basis is an OOB.
        let (_, guard_false, exit_join, body, mut cfg) = while_loop();
        let after = cfg.jump(Jump::Break, &[body]).expect("inside a loop");
        assert!(after.is_empty(), "a break terminates its block");
        assert!(
            cfg.preds()[exit_join].contains(&body),
            "the break edges straight to the join"
        );
        assert!(
            !cfg.preds()[guard_false].contains(&body),
            "the break must NOT pass through the guard-false assumption"
        );
    }

    #[test]
    fn test_continue_targets_the_header_so_the_guard_is_re_evaluated() {
        let (header, _, _, body, mut cfg) = while_loop();
        let after = cfg.jump(Jump::Continue, &[body]).expect("inside a loop");
        assert!(after.is_empty(), "a continue terminates its block");
        assert!(cfg.preds()[header].contains(&body));
    }

    #[test]
    fn test_close_loop_makes_the_header_a_back_edge_target() {
        // The back edge is what the widening machinery keys on: `back_edge_targets`
        // finds a loop header structurally, so a widening point is derived, never
        // guessed.
        let (header, _, _, body, mut cfg) = while_loop();
        assert!(
            !back_edge_targets(cfg.preds())[header],
            "no back edge yet — the header is not a widening point"
        );
        cfg.close_loop(header, &[body]);
        assert!(cfg.preds()[header].contains(&body));
        assert!(
            back_edge_targets(cfg.preds())[header],
            "the latch edge makes the header a widening point"
        );
    }

    #[test]
    fn test_a_jump_outside_any_loop_is_reported_and_changes_nothing() {
        // Malformed input must be a value the caller handles (its usual response
        // is to bail the function, keeping every check) — never a silently
        // dropped edge that leaves the graph claiming control flows onward.
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let n = cfg.push("stmt", &[]);
        let before = cfg.preds().to_vec();
        assert_eq!(
            cfg.jump(Jump::Break, &[n]),
            Err(NoEnclosingLoop { jump: Jump::Break })
        );
        assert_eq!(
            cfg.jump(Jump::Continue, &[n]),
            Err(NoEnclosingLoop {
                jump: Jump::Continue
            })
        );
        assert_eq!(cfg.preds(), before.as_slice(), "the graph is untouched");
    }

    #[test]
    fn test_a_jump_targets_the_innermost_loop_and_the_stack_unwinds() {
        // Nested loops: a jump names the innermost frame, and closing that frame
        // restores the outer one as the target.
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let outer_h = cfg.push("outer header", &[]);
        let outer_join = cfg.push("outer join", &[outer_h]);
        cfg.open_loop(outer_h, outer_join);
        let inner_h = cfg.push("inner header", &[outer_h]);
        let inner_join = cfg.push("inner join", &[inner_h]);
        cfg.open_loop(inner_h, inner_join);
        assert_eq!(cfg.loop_depth(), 2);

        let deep = cfg.push("deep stmt", &[inner_h]);
        cfg.jump(Jump::Break, &[deep]).expect("inside a loop");
        assert!(cfg.preds()[inner_join].contains(&deep), "innermost wins");
        assert!(!cfg.preds()[outer_join].contains(&deep));

        assert_eq!(
            cfg.close_frame(),
            Some(LoopFrame {
                header: inner_h,
                exit_join: inner_join
            })
        );
        assert_eq!(
            cfg.innermost_loop(),
            Some(LoopFrame {
                header: outer_h,
                exit_join: outer_join
            })
        );
        let shallow = cfg.push("shallow stmt", &[outer_h]);
        cfg.jump(Jump::Break, &[shallow])
            .expect("still in the outer");
        assert!(cfg.preds()[outer_join].contains(&shallow));

        assert!(cfg.close_frame().is_some());
        assert_eq!(cfg.loop_depth(), 0);
        assert!(cfg.innermost_loop().is_none());
    }

    #[test]
    fn test_a_jump_edges_every_node_of_the_frontier() {
        // A frontier can hold several nodes (both arms of an `if` reaching the
        // jump); every one of them must be wired, or a path silently vanishes.
        let (_, _, exit_join, _, mut cfg) = while_loop();
        let a = cfg.push("then", &[]);
        let b = cfg.push("else", &[]);
        cfg.jump(Jump::Break, &[a, b]).expect("inside a loop");
        assert!(cfg.preds()[exit_join].contains(&a));
        assert!(cfg.preds()[exit_join].contains(&b));
    }

    #[test]
    fn test_exits_are_recorded_once_in_first_seen_order() {
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let a = cfg.push("return", &[]);
        let b = cfg.push("throw", &[]);
        let c = cfg.push("tail", &[]);
        cfg.record_exit(b);
        cfg.record_exit(a);
        cfg.record_exit(b); // duplicate
        cfg.record_exits(&[c, a]);
        assert_eq!(cfg.exits(), &[b, a, c], "first-seen order, deduplicated");
    }

    #[test]
    fn test_an_empty_frontier_jump_is_a_no_op_but_still_succeeds() {
        // A jump reached by no path (dead code after a `return`) wires nothing,
        // yet is not an error — the enclosing loop exists.
        let (_, _, exit_join, _, mut cfg) = while_loop();
        let before = cfg.preds()[exit_join].clone();
        assert_eq!(cfg.jump(Jump::Break, &[]), Ok(Vec::new()));
        assert_eq!(cfg.preds()[exit_join], before);
    }

    #[test]
    fn test_close_loop_with_an_empty_body_exit_adds_no_back_edge() {
        // `while (c) { return; }` — the body never falls through, so there is no
        // latch and the header is not a widening point.
        let (header, _, _, _, mut cfg) = while_loop();
        cfg.close_loop(header, &[]);
        assert!(!back_edge_targets(cfg.preds())[header]);
    }

    #[test]
    fn test_payloads_stay_index_aligned_and_are_mutable_after_the_push() {
        // A builder fills a node's descriptor after pushing it (the payload is
        // discovered while walking the statement, not before).
        let mut cfg: StructuredCfg<u32> = StructuredCfg::new();
        let a = cfg.push(0, &[]);
        let b = cfg.push(0, &[a]);
        cfg.nodes_mut()[b] = 42;
        assert_eq!(cfg.nodes(), &[0, 42]);
        assert_eq!(cfg.node_count(), 2);
        assert_eq!(cfg.graph().succ()[a], vec![b]);
    }
}
