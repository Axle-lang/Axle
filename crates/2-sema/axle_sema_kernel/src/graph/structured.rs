//! Structured control flow — the loop-frame, jump-target and exit discipline
//! every builder that lowers structured source (`if` / `while` / `break` /
//! `continue` / `return`) into a [`CfgGraph`] repeats.
//!
//! [`CfgGraph`] holds the edges; it does not know that node 7 is a loop header
//! whose `break`s must land on node 9.
//!
//! That bookkeeping — a stack of enclosing loops, the set of terminating nodes,
//! wiring the latch back to the header — is identical for every such builder,
//! and getting one piece of it wrong is a *soundness* bug rather than a missed
//! optimisation. So it lives here, tested, instead of being re-derived per
//! analysis.
//!
//! # The frontier discipline
//!
//! A structured builder threads a **frontier**: the set of nodes control could
//! be at after the construct just built. A statement consumes the incoming
//! frontier and returns a new one; a terminator (`return`, `throw`, `break`,
//! `continue`) returns the **empty** frontier, because nothing flows past it.
//!
//! [`StructuredCfg`] owns the two frontier operations that are easy to get
//! wrong:
//!
//! - [`jump`](StructuredCfg::jump) — edge a frontier at an enclosing loop's
//!   header (`continue`) or exit join (`break`), and report when there is no
//!   enclosing loop rather than silently dropping the edge.
//! - [`close_loop`](StructuredCfg::close_loop) — wire the body's exit frontier
//!   back to the header, the back edge that makes the header a widening point.
//!
//! # A dropped edge is not a benign loss
//!
//! Every operation here reports the edges it could not wire, and none of them
//! swallows a failure.
//!
//! A missing edge removes a predecessor, hence a `meet`, and for a
//! **must**-analysis fewer merges give a *more precise* state — that is,
//! **more** facts "proven".
//!
//! A lost latch edge is the sharp case: the header stops being a
//! [`back_edge_targets`](crate::dataflow::back_edge_targets) hit, nothing
//! widens there, and the pre-loop bound is read as holding on every iteration.
//! The loop becomes indistinguishable from straight-line code and a check is
//! elided on a bound that breaks on the second pass. So a builder that cannot
//! wire an edge must bail the whole function, which keeps every check.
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
//!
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

/// A jump that could not be wired — malformed input the caller must reject
/// (a structured builder's usual response is to bail the whole function, which
/// keeps every check).
#[derive(Debug, PartialEq, Eq)]
pub enum JumpError {
    /// A `break` / `continue` outside any loop.
    NoEnclosingLoop {
        /// The jump that had no target.
        jump: Jump,
    },
    /// A frontier node, or the enclosing loop's target, is not a pushed node.
    Edge(CfgError),
}

impl From<CfgError> for JumpError {
    fn from(e: CfgError) -> Self {
        JumpError::Edge(e)
    }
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
    ///
    /// # Errors
    /// [`CfgError::PredOutOfRange`] when a predecessor has not been pushed.
    pub fn push(&mut self, payload: N, preds: &[usize]) -> Result<usize, CfgError> {
        self.graph.push(payload, preds)
    }

    /// `Ok` when `node` is a pushed node, [`CfgError::EdgeNodeOutOfRange`]
    /// otherwise — the check every edge target passes before any edge is wired,
    /// so a refused operation leaves the graph untouched.
    fn check_target(&self, node: usize) -> Result<(), CfgError> {
        let node_count = self.graph.node_count();
        if node < node_count {
            Ok(())
        } else {
            Err(CfgError::EdgeNodeOutOfRange { node, node_count })
        }
    }

    /// `Ok` when every id in `frontier` is a pushed node,
    /// [`CfgError::PredOutOfRange`] on the first that is not.
    fn check_sources(&self, frontier: &[usize]) -> Result<(), CfgError> {
        let node_count = self.graph.node_count();
        match frontier.iter().find(|&&p| p >= node_count) {
            Some(&pred) => Err(CfgError::PredOutOfRange { pred, node_count }),
            None => Ok(()),
        }
    }

    /// Forward to [`CfgGraph::add_edge`], which checks both ends.
    pub fn add_edge(&mut self, from: usize, node: usize) -> Result<(), CfgError> {
        self.graph.add_edge(from, node)
    }

    /// Enter a loop whose `continue` target is `header` and whose `break` target
    /// is `exit_join`.
    ///
    /// The two are separate parameters on purpose: `exit_join` must **not** be
    /// the guard-false node, or a `break` would inherit the loop guard's
    /// negation on a path where the guard held (see the module docs).
    ///
    /// # Errors
    /// [`CfgError::EdgeNodeOutOfRange`] when `header` or `exit_join` has not
    /// been pushed. The frame is validated here, where the mistake is made,
    /// rather than at each [`jump`](Self::jump) that later edges into it: a
    /// frame is a promise that two edge targets exist, and every jump in the
    /// body's extent rests on it. No frame is pushed on refusal.
    pub fn open_loop(&mut self, header: usize, exit_join: usize) -> Result<(), CfgError> {
        self.check_target(header)?;
        self.check_target(exit_join)?;
        self.loops.push(LoopFrame { header, exit_join });
        Ok(())
    }

    /// Leave the innermost loop, returning its frame (`None` outside any loop).
    ///
    /// Call this **after** the body is built, so a jump inside a nested
    /// construct built later cannot target a loop that has ended, and after
    /// [`close_loop`](Self::close_loop) wires the back edge, so a refused back
    /// edge leaves the frame of the loop it could not close in place.
    #[must_use = "the popped frame is the loop the builder just closed"]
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
    /// [`JumpError::NoEnclosingLoop`] when there is no enclosing loop,
    /// [`JumpError::Edge`] when a frontier node is not a pushed node. Both are
    /// decided **before** any edge is wired, so a refused jump leaves the graph
    /// untouched and a caller that bails loses nothing — a partly wired jump
    /// would claim control reaches the target on some paths and not others,
    /// which no bail can undo.
    pub fn jump(&mut self, jump: Jump, frontier: &[usize]) -> Result<Vec<usize>, JumpError> {
        let Some(frame) = self.loops.last().copied() else {
            return Err(JumpError::NoEnclosingLoop { jump });
        };
        let target = match jump {
            Jump::Break => frame.exit_join,
            Jump::Continue => frame.header,
        };
        self.check_target(target)?;
        self.check_sources(frontier)?;
        for &from in frontier {
            self.graph.add_edge(from, target)?;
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
    ///
    /// # Errors
    /// [`CfgError::EdgeNodeOutOfRange`] when `header` has not been pushed,
    /// [`CfgError::PredOutOfRange`] when a body exit has not been. This is the
    /// failure the module docs call the sharp one: a swallowed latch edge turns
    /// the loop into straight-line code for every engine downstream, so it is
    /// reported and the caller bails. Validated before any edge is wired.
    pub fn close_loop(&mut self, header: usize, body_exits: &[usize]) -> Result<(), CfgError> {
        self.check_target(header)?;
        self.check_sources(body_exits)?;
        for &from in body_exits {
            self.graph.add_edge(from, header)?;
        }
        Ok(())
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
    ///
    /// # Errors
    /// [`CfgError::PredOutOfRange`] when a node of `frontier` has not been
    /// pushed. Validated before anything is recorded, so a refusal leaves the
    /// exit set as it was: an exit naming no node would hand a postcondition
    /// check a block that does not exist.
    pub fn record_exits(&mut self, frontier: &[usize]) -> Result<(), CfgError> {
        self.check_sources(frontier)?;
        for &n in frontier {
            self.record_exit(n);
        }
        Ok(())
    }

    /// The terminating nodes, in the order first recorded. A postcondition
    /// (a class invariant, a summary) must hold at each.
    pub fn exits(&self) -> &[usize] {
        &self.exits
    }

    /// The predecessor lists, ready to feed [`crate::dataflow::forward_dataflow_widened`].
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

    /// Consume the builder into its `(preds, payloads, exits)` arrays — the
    /// shape a finished graph is handed on in, without cloning the payloads.
    pub fn into_parts(self) -> (Vec<Vec<usize>>, Vec<N>, Vec<usize>) {
        let (preds, nodes) = self.graph.into_parts();
        (preds, nodes, self.exits)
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
        let entry = cfg.push("entry", &[]).expect("no predecessors");
        let header = cfg.push("header", &[entry]).expect("entry is pushed");
        let guard_false = cfg.push("assume !c", &[header]).expect("header is pushed");
        let exit_join = cfg.push("join", &[guard_false]).expect("guard is pushed");
        cfg.open_loop(header, exit_join).expect("both are pushed");
        let guard_true = cfg.push("assume c", &[header]).expect("header is pushed");
        let body = cfg.push("body", &[guard_true]).expect("guard is pushed");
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
        assert_eq!(cfg.close_loop(header, &[body]), Ok(()));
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
        let n = cfg.push("stmt", &[]).expect("no predecessors");
        let before = cfg.preds().to_vec();
        assert_eq!(
            cfg.jump(Jump::Break, &[n]),
            Err(JumpError::NoEnclosingLoop { jump: Jump::Break })
        );
        assert_eq!(
            cfg.jump(Jump::Continue, &[n]),
            Err(JumpError::NoEnclosingLoop {
                jump: Jump::Continue
            })
        );
        assert_eq!(cfg.preds(), before.as_slice(), "the graph is untouched");
    }

    #[test]
    fn test_open_loop_with_an_unpushed_target_is_refused_and_pushes_no_frame() {
        // A frame is a promise that two edge targets exist. Accepting a
        // fabricated id here would defer the failure to every `break` in the
        // body — or, before the promise was checked at all, drop those edges
        // silently and leave a loop that reads as straight-line code.
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let h = cfg.push("header", &[]).expect("no predecessors");
        assert_eq!(
            cfg.open_loop(h, 9),
            Err(CfgError::EdgeNodeOutOfRange {
                node: 9,
                node_count: 1
            })
        );
        assert_eq!(cfg.loop_depth(), 0, "no frame was opened");
        assert!(cfg.innermost_loop().is_none());
    }

    #[test]
    fn test_a_jump_from_an_unpushed_frontier_node_is_reported_and_wires_nothing() {
        // The frontier is where a caller's own bookkeeping can go wrong; a
        // fabricated id must surface as a value, not vanish into a dropped edge.
        let (_, _, exit_join, body, mut cfg) = while_loop();
        let before = cfg.preds().to_vec();
        assert_eq!(
            cfg.jump(Jump::Break, &[body, 42]),
            Err(JumpError::Edge(CfgError::PredOutOfRange {
                pred: 42,
                node_count: 6
            }))
        );
        assert_eq!(
            cfg.preds(),
            before.as_slice(),
            "no partial wiring: the in-range half of the frontier is not edged either"
        );
        assert!(!cfg.preds()[exit_join].contains(&body));
    }

    #[test]
    fn test_close_loop_with_an_unpushed_body_exit_reports_instead_of_losing_the_latch() {
        // The sharp case. A dropped latch edge leaves the header without a back
        // edge, so nothing widens there and the pre-loop bound is read as
        // holding on every iteration — a check elided on a bound that breaks on
        // the second pass. The failure must reach the caller.
        let (header, _, _, body, mut cfg) = while_loop();
        assert_eq!(
            cfg.close_loop(header, &[body, 99]),
            Err(CfgError::PredOutOfRange {
                pred: 99,
                node_count: 6
            })
        );
        assert!(
            !back_edge_targets(cfg.preds())[header],
            "nothing was wired, and the caller is told so rather than left with \
             a loop that reads as straight-line code"
        );
    }

    #[test]
    fn test_a_jump_targets_the_innermost_loop_and_the_stack_unwinds() {
        // Nested loops: a jump names the innermost frame, and closing that frame
        // restores the outer one as the target.
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let outer_h = cfg.push("outer header", &[]).expect("no predecessors");
        let outer_join = cfg.push("outer join", &[outer_h]).expect("pushed");
        cfg.open_loop(outer_h, outer_join).expect("both are pushed");
        let inner_h = cfg.push("inner header", &[outer_h]).expect("pushed");
        let inner_join = cfg.push("inner join", &[inner_h]).expect("pushed");
        cfg.open_loop(inner_h, inner_join).expect("both are pushed");
        assert_eq!(cfg.loop_depth(), 2);

        let deep = cfg.push("deep stmt", &[inner_h]).expect("pushed");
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
        let shallow = cfg.push("shallow stmt", &[outer_h]).expect("pushed");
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
        let a = cfg.push("then", &[]).expect("no predecessors");
        let b = cfg.push("else", &[]).expect("no predecessors");
        cfg.jump(Jump::Break, &[a, b]).expect("inside a loop");
        assert!(cfg.preds()[exit_join].contains(&a));
        assert!(cfg.preds()[exit_join].contains(&b));
    }

    #[test]
    fn test_exits_are_recorded_once_in_first_seen_order() {
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let a = cfg.push("return", &[]).expect("no predecessors");
        let b = cfg.push("throw", &[]).expect("no predecessors");
        let c = cfg.push("tail", &[]).expect("no predecessors");
        cfg.record_exit(b);
        cfg.record_exit(a);
        cfg.record_exit(b); // duplicate
        assert_eq!(cfg.record_exits(&[c, a]), Ok(()));
        assert_eq!(cfg.exits(), &[b, a, c], "first-seen order, deduplicated");
    }

    /// Reddens if an unpushed node reaches the exit set, or if the in-range half
    /// is recorded before the refusal.
    #[test]
    fn test_record_exits_with_an_unpushed_node_is_refused_and_records_nothing() {
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let a = cfg.push("tail", &[]).expect("no predecessors");
        assert_eq!(
            cfg.record_exits(&[a, 99]),
            Err(CfgError::PredOutOfRange {
                pred: 99,
                node_count: 1
            })
        );
        assert!(cfg.exits().is_empty(), "the in-range node was not kept");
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
        assert_eq!(cfg.close_loop(header, &[]), Ok(()));
        assert!(!back_edge_targets(cfg.preds())[header]);
    }

    #[test]
    fn test_close_loop_wires_every_node_of_the_body_exit_frontier() {
        // A loop body ending in an `if` / `else` — the structured walker mints no
        // join node, so the body exits as a *set* of nodes and the latch must
        // leave from every one of them. Wiring only the last is a dropped back
        // edge, hence a dropped `meet`, and a **must**-analysis reads fewer merges
        // as *more* proven — the exact direction the module docs call the sharp
        // one.
        let (header, _, _, _, mut cfg) = while_loop();
        let a = cfg.push("then", &[]).expect("no predecessors");
        let b = cfg.push("else", &[]).expect("no predecessors");
        assert_eq!(cfg.close_loop(header, &[a, b]), Ok(()));
        assert!(cfg.preds()[header].contains(&a), "the then-arm latches");
        assert!(cfg.preds()[header].contains(&b), "the else-arm latches");
        assert!(back_edge_targets(cfg.preds())[header]);
    }

    #[test]
    fn test_payloads_stay_index_aligned_and_are_mutable_after_the_push() {
        // A builder fills a node's descriptor after pushing it (the payload is
        // discovered while walking the statement, not before).
        let mut cfg: StructuredCfg<u32> = StructuredCfg::new();
        let a = cfg.push(0, &[]).expect("no predecessors");
        let b = cfg.push(0, &[a]).expect("a is pushed");
        cfg.nodes_mut()[b] = 42;
        assert_eq!(cfg.nodes(), &[0, 42]);
        assert_eq!(cfg.node_count(), 2);
        assert_eq!(cfg.graph().succ()[a], vec![b]);
    }

    #[test]
    fn test_open_loop_with_an_unpushed_header_is_refused_and_pushes_no_frame() {
        // The header is checked first, so a valid exit join does not rescue an
        // invalid header into a frame.
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let join = cfg.push("join", &[]).expect("no predecessors");
        assert_eq!(
            cfg.open_loop(9, join),
            Err(CfgError::EdgeNodeOutOfRange {
                node: 9,
                node_count: 1
            })
        );
        assert_eq!(cfg.loop_depth(), 0, "no frame was opened");
    }

    #[test]
    fn test_close_loop_with_an_unpushed_header_is_refused_even_with_no_latch_to_wire() {
        // With no body exit there is no edge whose failure would reveal the bad
        // header, so the refusal must come from validating the header itself.
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        cfg.push("header", &[]).expect("no predecessors");
        assert_eq!(
            cfg.close_loop(7, &[]),
            Err(CfgError::EdgeNodeOutOfRange {
                node: 7,
                node_count: 1
            })
        );
        assert!(cfg.preds()[0].is_empty(), "nothing was wired");
    }

    #[test]
    fn test_a_jump_with_no_loop_is_named_before_its_frontier_is_examined() {
        // The missing loop is the fact the caller must learn about; a bad frontier
        // reported first would send it to the wrong node.
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        cfg.push("stmt", &[]).expect("no predecessors");
        assert_eq!(
            cfg.jump(Jump::Break, &[42]),
            Err(JumpError::NoEnclosingLoop { jump: Jump::Break })
        );
    }

    #[test]
    fn test_a_jump_reports_the_first_unpushed_frontier_node_in_order() {
        let (_, _, _, _, mut cfg) = while_loop();
        assert_eq!(
            cfg.jump(Jump::Break, &[42, 77]),
            Err(JumpError::Edge(CfgError::PredOutOfRange {
                pred: 42,
                node_count: 6
            }))
        );
    }

    #[test]
    fn test_continue_in_a_nested_loop_re_enters_the_inner_header_not_the_outer() {
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let outer_h = cfg.push("outer header", &[]).expect("no predecessors");
        let outer_join = cfg.push("outer join", &[outer_h]).expect("pushed");
        cfg.open_loop(outer_h, outer_join).expect("both are pushed");
        let inner_h = cfg.push("inner header", &[outer_h]).expect("pushed");
        let inner_join = cfg.push("inner join", &[inner_h]).expect("pushed");
        cfg.open_loop(inner_h, inner_join).expect("both are pushed");
        let deep = cfg.push("deep stmt", &[inner_h]).expect("pushed");
        cfg.jump(Jump::Continue, &[deep]).expect("inside a loop");
        assert!(
            cfg.preds()[inner_h].contains(&deep),
            "continue lands on the innermost header"
        );
        assert!(!cfg.preds()[outer_h].contains(&deep));
    }

    #[test]
    fn test_into_parts_hands_back_the_exits_alongside_the_graph() {
        let mut cfg: StructuredCfg<&str> = StructuredCfg::new();
        let ret = cfg.push("return", &[]).expect("no predecessors");
        cfg.record_exit(ret);
        let (preds, nodes, exits) = cfg.into_parts();
        assert_eq!(preds, vec![Vec::<usize>::new()]);
        assert_eq!(nodes, vec!["return"]);
        assert_eq!(exits, vec![ret], "the exit survives the consumption");
    }

    #[test]
    fn test_jump_error_from_a_cfg_error_wraps_it_as_an_edge_failure() {
        let wrapped = JumpError::from(CfgError::PredOutOfRange {
            pred: 3,
            node_count: 1,
        });
        assert_eq!(
            wrapped,
            JumpError::Edge(CfgError::PredOutOfRange {
                pred: 3,
                node_count: 1
            })
        );
    }
}
