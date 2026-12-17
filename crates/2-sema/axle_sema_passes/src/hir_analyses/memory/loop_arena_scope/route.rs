//! How an arena value left one iteration.
//!
//! Entry: the checker's escape gate met an arena value leaving the body. Exit:
//! the [`EscapeRoute`] naming how it left, carried by the reading the journal
//! line renders. The route is a fact about the node the checker stopped at; the
//! [`IterationEscape`](super::verdict::IterationEscape) pairs it with that node.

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
                "it is read by an `async` block, which runs on a frame after the iteration may have rewound"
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
