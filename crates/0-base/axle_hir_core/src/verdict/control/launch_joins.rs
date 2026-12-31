//! Whether the tasks launched on a local are joined by the frame that launched
//! them.

/// Whether the tasks launched on a local are joined by the frame that launched them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LaunchJoins {
    /// Nothing proves it: a task may still read a value the local held when the
    /// frame moves on, so no scope releases that value.
    #[default]
    Unproven,
    /// Every launch that reads the local is a pooled task that only borrows its
    /// arguments or leaves them open, and an `await` of its future ends the task on
    /// every path to a normal exit. A path that raises is not covered.
    AwaitedAtEveryNormalExit,
    /// A wait with a deadline may expire on a path the frame goes on from, so a task may
    /// still read the value at an exit of any kind.
    MayOutliveTheFrame,
}
