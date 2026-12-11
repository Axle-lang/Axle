//! Whether a conditional branch is taken in a pattern nothing can anticipate.
//!
//! The default states nothing: a missing verdict costs a hint, never correctness.

/// Whether a conditional branch is expected to be taken in a pattern nothing
/// static or dynamic can anticipate.
///
/// Read by codegen to decide whether the branch carries LLVM's `!unpredictable`
/// hint. `Unknown` — the default — states nothing and is what an unrun analysis
/// leaves behind, so a missing verdict costs a missed hint and never
/// correctness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BranchPredictability {
    /// No claim about the branch.
    #[default]
    Unknown,
    /// The branch chooses between two cheap values by comparing two loaded
    /// values: the outcome follows the data, not the control flow.
    Unpredictable,
}
