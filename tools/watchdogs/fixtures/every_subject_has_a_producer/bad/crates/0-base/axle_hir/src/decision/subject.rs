//! A Subject enumeration with a variant nothing files.

/// The axis a decision was taken on.
pub enum Subject {
    /// Whether an indexed access keeps its guard.
    BoundsCheck,
    /// Whether a self-recursive call becomes a loop — and nobody files it.
    TailCall,
    /// Filed by the schedule observer for every pass.
    PassEffect,
}
