//! Null safety analysis: detect null pointer dereferences.
//!
//! Algorithm:
//! 1. Track nullable types: `T | null`
//! 2. For each use, check if the pointer could be null
//! 3. Perform null narrowing: `if (x != null)` makes `x` non-null inside the block
//! 4. Detect unsafe narrowing: operations that don't guarantee null safety

use crate::cfg::CFG;
use crate::error::SafetyError;
use axle_ast::FunctionDecl;

/// Null state of a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NullState {
    NotNull,   // Guaranteed not null
    MaybeNull, // Might be null
    Null,      // Definitely null
}

impl NullState {
    /// Merge two null states from different paths.
    #[allow(dead_code)]
    fn merge(self, other: NullState) -> NullState {
        match (self, other) {
            // If both agree, return that
            (a, b) if a == b => a,
            // Otherwise, it might be null
            _ => NullState::MaybeNull,
        }
    }

    /// Check if this state is unsafe for dereference.
    #[allow(dead_code)]
    fn requires_check(self) -> bool {
        matches!(self, NullState::MaybeNull | NullState::Null)
    }
}

/// Check for null dereference violations in a function.
pub fn check(_cfg: &CFG, _func: &FunctionDecl) -> Vec<SafetyError> {
    // Placeholder for future implementation
    // Full implementation would:
    // 1. Track null state through CFG
    // 2. Detect null checks and narrow types
    // 3. Report unsafe dereferences
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_null_state_merge_same() {
        assert_eq!(
            NullState::NotNull.merge(NullState::NotNull),
            NullState::NotNull
        );
    }

    #[test]
    fn test_null_state_merge_different() {
        assert_eq!(
            NullState::NotNull.merge(NullState::MaybeNull),
            NullState::MaybeNull
        );
    }

    #[test]
    fn test_null_state_requires_check() {
        assert!(!NullState::NotNull.requires_check());
        assert!(NullState::MaybeNull.requires_check());
        assert!(NullState::Null.requires_check());
    }
}
