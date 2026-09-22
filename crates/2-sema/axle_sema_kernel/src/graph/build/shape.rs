//! The vocabulary a caller describes a construct in: the shapes the driver can
//! wire, what follows one, and the tokens that pair an opened loop or branch
//! with its close.
//!
//! Data only — no node is minted here. The wiring that consumes these lives in
//! [`super::builder`], and the invariant that every id comes from it is stated
//! on [`super`].

use super::frontier::Frontier;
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
pub(super) struct LoopIds {
    pub(super) header: usize,
    pub(super) exit_join: usize,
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
    pub(super) ids: Option<LoopIds>,
    /// The loop-stack depth while the body is built.
    pub(super) depth: usize,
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
