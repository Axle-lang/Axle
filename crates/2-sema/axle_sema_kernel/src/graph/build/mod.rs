//! The structured-descent driver: the caller describes the **shape** of a
//! construct, the kernel wires the graph and hands back the frontier that
//! follows.
//!
//! # Role
//!
//! [`crate::graph::cfg::CfgGraph`] owns the edges and
//! [`crate::graph::structured::StructuredCfg`] owns the loop-frame and exit
//! bookkeeping. What sits above both — the frontier discipline, and the
//! `if` / `while` wiring that turns a source construct into nodes and edges —
//! is what a lowering actually rewrites each time it is re-derived, and it is
//! what lives here. A caller supplies a payload type and a shape per construct;
//! it never supplies a node number.
//!
//! # The invariant this exists for
//!
//! **Every id in the finished graph is minted here and never received from the
//! caller.** A predecessor is an index into the predecessor lists themselves,
//! and the engines built on them dereference it directly; an id a caller
//! computed is an id a caller can compute wrongly. Routing every construct
//! through this driver removes the parameter through which that mistake enters,
//! so [`BuiltCfg`]'s in-range guarantee is structural rather than checked.
//!
//! Three further properties follow from the same source:
//!
//! - **No node is minted from unreachable code** ([`Frontier::dead`]), so an
//!   empty predecessor list means the function entry and nothing else.
//! - **A `break` reaches the exit join without passing the guard-false node**,
//!   the soundness shape [`crate::graph::structured`] documents: leaving a loop
//!   with the guard still true must not inherit the assumption that it is
//!   false.
//! - **A failure to wire is returned, never absorbed.** A dropped edge removes
//!   a merge, and for a must-analysis fewer merges give a *more precise* state —
//!   that is, more facts "proven". The sharp case is a lost latch: the loop
//!   reads as straight-line code, nothing widens at the header, and a bound that
//!   breaks on the second iteration is taken as holding on every one. The caller
//!   that receives the error bails the function, which keeps every check.
//!
//! # A loop is not a [`Shape`]
//!
//! Every other construct is wired in one call, because the caller has nothing
//! to build in the middle of it. A loop does: its body is built *between* the
//! header and the latch, and the body's jumps need the frame open while they
//! are walked. So a loop is [`open_loop`](StructuredBuilder::open_loop) /
//! [`close_loop_with`](StructuredBuilder::close_loop_with), and the handle the
//! first returns carries the nesting depth the second checks — pairing the two
//! becomes a refusal rather than a discipline.
//!
//! Language-agnostic (L0, R-09): node ids are bare `usize`, the payload `N` is a
//! caller generic, and nothing here learns what a node contains.

pub mod built;
pub mod frontier;

pub use built::BuiltCfg;
pub use frontier::Frontier;

use crate::error::KernelError;
use crate::graph::structured::{LoopFrame, StructuredCfg};

/// Re-exported so a caller naming a [`Shape::Jump`] imports one module, not two.
pub use crate::graph::structured::Jump;

/// A construct the driver can wire in a single call.
///
/// The kernel does not know what an `if` of the caller's language is; it knows
/// how to wire these shapes. A construct the caller cannot express as one of
/// them is its own to refuse — the driver invents no default shape, because a
/// guessed shape is an edge nobody wrote.
pub enum Shape<N> {
    /// One node: a statement, an assumption, an assignment.
    Leaf {
        /// The payload the node carries.
        payload: N,
    },
    /// A condition node followed by up to one node per arm, joining straight
    /// away — the shape of a branch whose arms are single nodes (a pair of
    /// guard assumptions, say). An arm with no node of its own continues from
    /// the condition. For arms the caller builds itself, use
    /// [`open_branch`](StructuredBuilder::open_branch).
    Branch {
        /// The condition node's payload.
        cond: N,
        /// The then-arm's single node, if it has one.
        then_arm: Option<N>,
        /// The else-arm's single node, if it has one.
        else_arm: Option<N>,
    },
    /// `break` or `continue`: edge the incoming frontier at the innermost
    /// enclosing loop and stop. Wires no node of its own.
    Jump(Jump),
    /// A node nothing flows past — `return`, `throw`. Recorded as a graph exit.
    Terminator {
        /// The payload the node carries.
        payload: N,
    },
}

/// What follows a wired construct.
pub enum Step {
    /// Control continues from this frontier.
    Continues(Frontier),
    /// Nothing flows past — a terminator, a jump, or a construct in
    /// unreachable code.
    Terminated,
}

impl Step {
    /// The frontier to hand the next construct: the one carried, or the dead
    /// frontier. The shape a caller threading a statement list wants.
    pub fn frontier(self) -> Frontier {
        match self {
            Step::Continues(f) => f,
            Step::Terminated => Frontier::dead(),
        }
    }
}

/// The four nodes a loop is made of, named so no two of them can be swapped.
///
/// `exit_join` is deliberately not `guard_false`: a `break` leaves with the
/// guard still **true**, so its edge must reach the join without passing
/// through the node that assumes the guard false.
pub struct LoopPlan<N> {
    /// The header, re-evaluating the guard — where `continue` lands.
    pub header: N,
    /// The assumption that the guard held; the body descends from it.
    pub guard_true: N,
    /// The assumption that the guard failed; the ordinary way out.
    pub guard_false: N,
    /// The join every exit path meets at — where `break` lands.
    pub exit_join: N,
}

/// The node ids of an opened loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LoopIds {
    header: usize,
    exit_join: usize,
}

/// The token [`StructuredBuilder::open_loop`] returns and
/// [`StructuredBuilder::close_loop_with`] consumes.
///
/// It carries the nesting depth the body must be built at, so a construct that
/// leaked or over-popped a frame in between is refused at the close instead of
/// silently retargeting the next `break`.
pub struct LoopHandle {
    /// `None` when the loop was opened in unreachable code and no node was
    /// minted for it.
    ids: Option<LoopIds>,
    /// The loop-stack depth while the body is built.
    depth: usize,
}

/// What [`StructuredBuilder::open_loop`] hands back: the token that closes the
/// loop, and the frontier its body starts from.
pub struct LoopOpening {
    /// Pass this to [`StructuredBuilder::close_loop_with`].
    pub handle: LoopHandle,
    /// The frontier the loop body is built from. Dead when the loop itself was
    /// unreachable, so the body's constructs mint nothing and the caller needs
    /// no special case.
    pub body: Frontier,
}

/// The two arm frontiers an opened branch offers.
pub struct BranchArms {
    /// Build the then-arm from here.
    pub then_arm: Frontier,
    /// Build the else-arm from here.
    pub else_arm: Frontier,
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
        // A live frontier naming no node is the body's entry: control arrives
        // from outside the graph. It is recorded now because a latch wired later
        // would give this node a predecessor, after which the adjacency alone
        // cannot tell it from an ordinary merge.
        if from.nodes().is_empty() {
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
        match self.cfg.close_frame() {
            Some(frame) if frame == expected => {}
            _ => {
                return Err(KernelError::LoopFrameMismatch {
                    expected_depth: handle.depth,
                    actual_depth,
                })
            }
        }
        self.cfg.close_loop(ids.header, body_tail.nodes())?;
        Ok(Frontier::at(ids.exit_join))
    }

    /// Record every node of `frontier` as a terminating node — the body's
    /// fallthrough tail. Terminators wired through [`Shape::Terminator`] record
    /// themselves.
    pub fn record_exits(&mut self, frontier: &Frontier) {
        self.cfg.record_exits(frontier.nodes());
    }

    /// Finish, yielding the graph the engines downstream consume.
    pub fn finish(self) -> BuiltCfg<N> {
        let (preds, nodes, exits) = self.cfg.into_parts();
        BuiltCfg::new(preds, nodes, exits, self.headers, self.seeds)
    }
}

#[cfg(test)]
mod tests;
