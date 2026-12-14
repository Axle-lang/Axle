//! How an arena value left one iteration, and what a reading of a body found.
//!
//! Entry: the checker's walk of one loop body. Exit: an [`IterationReading`]
//! carrying the [`IterationArena`] verdict together with the evidence it rests
//! on, the first arena allocation met and the first escape with its route. The
//! stamp reads the verdict and the journal reads the evidence, from the one
//! walk, so the two cannot disagree about a loop.

use axle_hir_core::ids::HirNodeId;

use super::verdict::IterationArena;

/// The route an arena value took out of the iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EscapeRoute {
    /// The value of a `return` or a `throw`.
    ExitValue,
    /// An argument of a call that keeps it, or whose result may name it.
    KeptByCall,
    /// An operand of a launch: the task runs past the iteration.
    Launched,
    /// An argument moved into a coroutine frame.
    CoroutineArgument,
    /// An `async` block, which runs on a frame after the iteration rewound.
    ReadByAsyncBlock,
    /// Written through an outer local, a parameter, a field, an element or a
    /// dereference.
    StoredOutsideIteration,
    /// Embedded in a struct, array, tuple, enum payload or concatenation.
    HeldByAggregate,
    /// Behind an `&`.
    AddressTaken,
    /// Laundered through a cast.
    Cast,
}

impl EscapeRoute {
    /// This route when `holds`, otherwise no escape at all.
    pub(super) fn when(self, holds: bool) -> Option<Self> {
        match holds {
            true => Some(self),
            false => None,
        }
    }

    /// The route in the words a journal line carries.
    pub(super) fn words(self) -> &'static str {
        match self {
            EscapeRoute::ExitValue => "it is the value a `return` or `throw` carries out",
            EscapeRoute::KeptByCall => {
                "it is passed to a call that keeps it, or whose result may name it"
            }
            EscapeRoute::Launched => {
                "it is handed to a launched task, which runs past the iteration"
            }
            EscapeRoute::CoroutineArgument => "it is moved into a coroutine frame",
            EscapeRoute::ReadByAsyncBlock => {
                "an `async` block runs on a frame after the iteration may have rewound"
            }
            EscapeRoute::StoredOutsideIteration => {
                "it is stored into an outer local, a parameter, a field, an element or a dereference"
            }
            EscapeRoute::HeldByAggregate => {
                "it is embedded in an aggregate that may outlive the iteration"
            }
            EscapeRoute::AddressTaken => "its address is taken",
            EscapeRoute::Cast => "it is laundered through a cast",
        }
    }
}

/// The first escape a walk found, and the expression it was met at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IterationEscape {
    /// How the value left.
    pub(super) route: EscapeRoute,
    /// The expression the route was met at.
    pub(super) at: HirNodeId,
}

/// What one reading of a loop body found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IterationReading {
    /// The verdict.
    pub(super) arena: IterationArena,
    /// The first expression that bumps arena storage, if any does.
    pub(super) first_alloc: Option<HirNodeId>,
    /// The first escape, if the verdict is [`IterationArena::Escapes`].
    pub(super) escape: Option<IterationEscape>,
}
