//! Why an allocation escapes its frame: the position the walk found it in.
//!
//! The arena takes a value only when its frame's rewind is the last thing that
//! can reach it, so a refusal is only useful to a reader who can tell which
//! position ruled it out. Each rule of the walk files its own route, and the
//! decision journal carries it as the refusal's detail.

/// The escape position that kept an allocation out of the arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::hir_passes::memory::escape::arena) enum EscapeRoute {
    /// Returned, or the function body's value.
    Returned,
    /// Thrown.
    Thrown,
    /// Handed to the base class's constructor.
    HandedToBaseConstructor,
    /// Released by hand with `free`, which cannot take back an arena block.
    ReleasedByHand,
    /// One branch of a value-producing `if`, `?:` or `match`, whose result
    /// may flow anywhere the parent expects.
    BranchOfAConditionalValue,
    /// An argument the callee keeps: an `own` parameter, a value it moves into
    /// a container it owns, or a function value it may store.
    KeptByTheCallee,
    /// Its constructor parks the object it builds in a holder that outlives
    /// the frame.
    ParkedByItsConstructor,
    /// An argument the object under construction keeps.
    KeptByTheObjectBuilt,
    /// Handed to a task or a thread.
    CrossesToAnotherTask,
    /// Counted or shared: `share`, or a refcount operation on it.
    SharedOrCounted,
    /// Stored through a parameter or a pointer, into storage the caller owns.
    StoredOutsideTheFrame,
    /// Stored into a field or an element of a place this walk cannot tie to
    /// an allocation of the frame.
    StoredIntoAnUnprovenPlace,
    /// An owned object stored into a container whose destructor frees it with
    /// `free`, which an arena block cannot undergo.
    FreedByItsContainer,
    /// An element of an aggregate value that may flow out.
    InAnAggregateValue,
    /// Reassigned into a name that escapes.
    ReassignedIntoAnEscapingName,
    /// Held by a container that escapes.
    HeldByAnEscapingContainer,
}

impl EscapeRoute {
    /// The route as a journal detail names it.
    pub(in crate::hir_passes::memory::escape::arena) fn detail(self) -> &'static str {
        match self {
            EscapeRoute::Returned => "it is returned, so the caller reads it after the rewind",
            EscapeRoute::Thrown => "it is thrown past the frame",
            EscapeRoute::HandedToBaseConstructor => "it is handed to the base constructor",
            EscapeRoute::ReleasedByHand => "it is released with `free`, which takes no arena block",
            EscapeRoute::BranchOfAConditionalValue => {
                "it is one branch of a conditional value that may flow out"
            }
            EscapeRoute::KeptByTheCallee => "a callee keeps it",
            EscapeRoute::ParkedByItsConstructor => {
                "its constructor parks it in a holder that outlives the frame"
            }
            EscapeRoute::KeptByTheObjectBuilt => "the object it is handed to keeps it",
            EscapeRoute::CrossesToAnotherTask => "it crosses to another task",
            EscapeRoute::SharedOrCounted => "it is shared or counted",
            EscapeRoute::StoredOutsideTheFrame => {
                "it is stored through a parameter or a pointer into the caller's storage"
            }
            EscapeRoute::StoredIntoAnUnprovenPlace => {
                "it is stored into a place not tied to an allocation of the frame"
            }
            EscapeRoute::FreedByItsContainer => {
                "it is stored into a container whose destructor frees it with `free`"
            }
            EscapeRoute::InAnAggregateValue => {
                "it is an element of an aggregate value that may flow out"
            }
            EscapeRoute::ReassignedIntoAnEscapingName => {
                "it is reassigned into a name that escapes"
            }
            EscapeRoute::HeldByAnEscapingContainer => "it is held by a container that escapes",
        }
    }
}
