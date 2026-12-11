//! What one expression form does to the frame evaluating it.
//!
//! The verdict alone: the classification of an expression is written beside the
//! tree, in `axle_hir`.

/// What one expression form does to the frame evaluating it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspensionKind {
    /// The body gives its native frame up and takes it back: `await`, and
    /// `await … timeout(ms)`. The one statement here is `synchronized`,
    /// whose frame parks until the monitor's current holder leaves.
    LeavesFrame,
    /// The form mints a frame of its **own**: `spawn`. Its arguments are
    /// still evaluated on this frame.
    OwnsItsOwnFrame,
    /// The form is a body of its own, none of which runs on this frame:
    /// `async { }`.
    IsAnotherBody,
    /// The form does not touch the frame.
    DoesNotSuspend,
}
