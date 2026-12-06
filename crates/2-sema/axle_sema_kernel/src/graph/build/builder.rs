//! The driver itself: the frontier discipline, and the wiring that turns a
//! described [`Shape`] into nodes and edges.
//!
//! Every node id in the finished graph is minted here — see [`super`] for why
//! that is the invariant this module exists to hold.

use super::built::BuiltCfg;
use super::frontier::Frontier;
use super::shape::{BranchArms, LoopHandle, LoopIds, LoopOpening, LoopPlan, Shape, Step};
use crate::error::KernelError;
use crate::graph::structured::{LoopFrame, StructuredCfg};

/// Whether a body's fallthrough was recorded as its exits. A refusal names a
/// node the builder never minted, so the walk that produced it went wrong and a
/// graph missing an exit proves nothing.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitRecording {
    /// Every node of the tail is now an exit.
    Recorded,
    /// The tail named a node the builder never minted; nothing was recorded.
    Refused,
}

impl ExitRecording {
    /// `true` for [`ExitRecording::Refused`].
    pub fn is_refused(self) -> bool {
        self == ExitRecording::Refused
    }
}

/// The driven builder. `N` is the caller's per-node payload.
pub struct StructuredBuilder<N> {
    cfg: StructuredCfg<N>,
    /// The loop headers, in the order their loops were opened — the widening
    /// points, derived from the frames rather than from edge numbering.
    headers: Vec<usize>,
    /// The nodes minted from [`Frontier::entry`]. Recorded when they are minted,
    /// because a latch wired later can give such a node a predecessor and the
    /// adjacency then stops saying control enters there.
    seeds: Vec<usize>,
}

impl<N> Default for StructuredBuilder<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<N> StructuredBuilder<N> {
    /// An empty builder.
    pub fn new() -> Self {
        StructuredBuilder {
            cfg: StructuredCfg::new(),
            headers: Vec::new(),
            seeds: Vec::new(),
        }
    }

    /// The number of nodes minted so far.
    pub fn node_count(&self) -> usize {
        self.cfg.node_count()
    }

    /// How deeply loops are currently nested.
    pub fn loop_depth(&self) -> usize {
        self.cfg.loop_depth()
    }

    /// Mint a node carrying `payload` whose predecessors are `from`'s nodes.
    /// Every id involved was minted here, so the only failure this can surface
    /// is a builder invariant broken, which is why it propagates rather than
    /// being absorbed.
    fn mint(&mut self, payload: N, from: &Frontier) -> Result<usize, KernelError> {
        let id = self.cfg.push(payload, from.nodes())?;
        // A frontier carrying the entry arrival means control reaches this node
        // from outside the graph, alone or merged with other nodes. It is
        // recorded now because a latch wired later would give this node a
        // predecessor, after which the adjacency alone cannot tell it from an
        // ordinary merge.
        if from.arrives_from_entry() {
            self.seeds.push(id);
        }
        Ok(id)
    }

    /// Wire one construct from `incoming` and return the frontier that follows.
    ///
    /// # Errors
    /// [`KernelError::JumpOutsideLoop`] when a [`Shape::Jump`] has no enclosing
    /// loop — the one malformed input a caller can actually produce here, since
    /// it comes from the caller's own source rather than from a node id.
    pub fn step(&mut self, incoming: &Frontier, shape: Shape<N>) -> Result<Step, KernelError> {
        match shape {
            Shape::Leaf { payload } => {
                if incoming.is_dead() {
                    return Ok(Step::Terminated);
                }
                let id = self.mint(payload, incoming)?;
                Ok(Step::Continues(Frontier::at(id)))
            }
            Shape::Branch {
                cond,
                then_arm,
                else_arm,
            } => {
                if incoming.is_dead() {
                    return Ok(Step::Terminated);
                }
                let cond_at = Frontier::at(self.mint(cond, incoming)?);
                let then_f = self.arm(then_arm, &cond_at)?;
                let else_f = self.arm(else_arm, &cond_at)?;
                Ok(Step::Continues(Frontier::union(&[then_f, else_f])))
            }
            // A jump is checked even in unreachable code: its frontier is empty
            // so it wires nothing, but "there is no loop to break out of" is a
            // property of the source, not of whether that source runs.
            Shape::Jump(jump) => {
                self.cfg.jump(jump, incoming.nodes())?;
                Ok(Step::Terminated)
            }
            Shape::Terminator { payload } => {
                if incoming.is_dead() {
                    return Ok(Step::Terminated);
                }
                let id = self.mint(payload, incoming)?;
                self.cfg.record_exit(id);
                Ok(Step::Terminated)
            }
        }
    }

    /// One arm of an inline branch: its own node, or the condition node when
    /// the arm carries none.
    fn arm(&mut self, payload: Option<N>, cond_at: &Frontier) -> Result<Frontier, KernelError> {
        match payload {
            Some(p) => Ok(Frontier::at(self.mint(p, cond_at)?)),
            None => Ok(cond_at.clone()),
        }
    }

    /// Open a branch whose arms the caller builds itself: mint the condition
    /// node and hand back the frontier each arm starts from. Close it with
    /// [`close_branch`](Self::close_branch).
    ///
    /// # Errors
    /// Propagates a builder-invariant failure from minting the condition node.
    pub fn open_branch(&mut self, incoming: &Frontier, cond: N) -> Result<BranchArms, KernelError> {
        if incoming.is_dead() {
            return Ok(BranchArms {
                then_arm: Frontier::dead(),
                else_arm: Frontier::dead(),
            });
        }
        let at = Frontier::at(self.mint(cond, incoming)?);
        Ok(BranchArms {
            then_arm: at.clone(),
            else_arm: at,
        })
    }

    /// Join the tails of any number of arms at a single node, and return the
    /// frontier after the branch.
    ///
    /// Every tail that is dead contributes no predecessor, and a join all of
    /// whose arms are dead is not minted at all — the branch simply does not
    /// fall through.
    ///
    /// # Errors
    /// Propagates a builder-invariant failure from minting the join node.
    pub fn close_branch(&mut self, tails: &[Frontier], join: N) -> Result<Frontier, KernelError> {
        let merged = Frontier::union(tails);
        if merged.is_dead() {
            return Ok(Frontier::dead());
        }
        Ok(Frontier::at(self.mint(join, &merged)?))
    }

    /// Open a loop: mint its four nodes, push the frame the body's jumps read,
    /// and hand back the token that closes it plus the body's starting
    /// frontier.
    ///
    /// The nodes are wired `header → guard_false → exit_join` and
    /// `header → guard_true`, so the ordinary way out carries the guard's
    /// negation and the `break` way out — which lands on `exit_join` — does not.
    ///
    /// An unreachable loop mints nothing and pushes no frame; the handle and
    /// body frontier it returns still compose, so the caller writes no special
    /// case.
    ///
    /// # Errors
    /// Propagates a builder-invariant failure from minting one of the nodes.
    pub fn open_loop(
        &mut self,
        incoming: &Frontier,
        plan: LoopPlan<N>,
    ) -> Result<LoopOpening, KernelError> {
        if incoming.is_dead() {
            return Ok(LoopOpening {
                handle: LoopHandle {
                    ids: None,
                    depth: self.cfg.loop_depth(),
                },
                body: Frontier::dead(),
            });
        }
        let header = self.mint(plan.header, incoming)?;
        let at_header = Frontier::at(header);
        let guard_false = self.mint(plan.guard_false, &at_header)?;
        let exit_join = self.mint(plan.exit_join, &Frontier::at(guard_false))?;
        let guard_true = self.mint(plan.guard_true, &at_header)?;
        self.cfg.open_loop(header, exit_join)?;
        self.headers.push(header);
        Ok(LoopOpening {
            handle: LoopHandle {
                ids: Some(LoopIds { header, exit_join }),
                depth: self.cfg.loop_depth(),
            },
            body: Frontier::at(guard_true),
        })
    }

    /// Close a loop: wire the latch edge from the body's tail back to the
    /// header, pop the frame, and return the frontier after the loop.
    ///
    /// # Errors
    /// [`KernelError::LoopFrameMismatch`] when the frame on top is not the one
    /// this handle opened — a construct built inside the body left a frame open
    /// or popped one it did not own, and every `break` after that point would
    /// have targeted the wrong loop. No edge is wired on refusal, so the caller
    /// that bails the function loses nothing it could have kept.
    pub fn close_loop_with(
        &mut self,
        handle: LoopHandle,
        body_tail: &Frontier,
    ) -> Result<Frontier, KernelError> {
        let actual_depth = self.cfg.loop_depth();
        if actual_depth != handle.depth {
            return Err(KernelError::LoopFrameMismatch {
                expected_depth: handle.depth,
                actual_depth,
            });
        }
        let Some(ids) = handle.ids else {
            return Ok(Frontier::dead());
        };
        // The depth matching is not enough on its own: a body that opened and
        // closed one loop of its own leaves the count right and could still put
        // the wrong frame on top. The frame is compared, not counted.
        let expected = LoopFrame {
            header: ids.header,
            exit_join: ids.exit_join,
        };
        // Every check precedes the pop: a refusal must leave the frame in place,
        // or a forged handle (or a tail naming no node) would remove a loop it
        // never closed.
        if self.cfg.innermost_loop() != Some(expected) {
            return Err(KernelError::LoopFrameMismatch {
                expected_depth: handle.depth,
                actual_depth,
            });
        }
        self.cfg.close_loop(ids.header, body_tail.nodes())?;
        if self.cfg.close_frame() != Some(expected) {
            return Err(KernelError::LoopFrameMismatch {
                expected_depth: handle.depth,
                actual_depth,
            });
        }
        Ok(Frontier::at(ids.exit_join))
    }

    /// Record every node of `frontier` as a terminating node — the body's
    /// fallthrough tail. Terminators wired through [`Shape::Terminator`] record
    /// themselves.
    ///
    /// [`ExitRecording::Refused`] when the frontier names a node this builder
    /// never minted; no exit is recorded then, and the walk that produced the
    /// frontier went wrong.
    pub fn record_exits(&mut self, frontier: &Frontier) -> ExitRecording {
        match self.cfg.record_exits(frontier.nodes()) {
            Ok(()) => ExitRecording::Recorded,
            Err(_) => ExitRecording::Refused,
        }
    }

    /// Finish, yielding the graph the engines downstream consume.
    pub fn finish(self) -> BuiltCfg<N> {
        let (preds, nodes, exits) = self.cfg.into_parts();
        BuiltCfg::new(preds, nodes, exits, self.headers, self.seeds)
    }
}
