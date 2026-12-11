//! The LLVM words of the metadata layer.
//!
//! Entry: none; constants only. Exit: each is a name the linked LLVM reads.

/// The named metadata LLVM reads as "who produced this module".
pub(super) const LL_IDENT_METADATA: &str = "llvm.ident";

/// The discriminator of a `!prof` node — the leading token of a branch-weight
/// tuple, a word LLVM's profile reader resolves by name.
pub(super) const LL_BRANCH_WEIGHTS: &str = "branch_weights";
