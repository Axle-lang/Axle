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
/// TODO(05-SAFETY.md): Needed when check() is implemented for flow-sensitive analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NullState {
    NotNull,
    MaybeNull,
    Null,
}

impl NullState {
    #[allow(dead_code)]
    fn merge(self, other: NullState) -> NullState {
        match (self, other) {
            (a, b) if a == b => a,
            _ => NullState::MaybeNull,
        }
    }

    #[allow(dead_code)]
    fn requires_check(self) -> bool {
        matches!(self, NullState::MaybeNull | NullState::Null)
    }
}

/// Check for null dereference violations in a function.
///
/// TODO(05-SAFETY.md): Implement flow-sensitive null tracking and dereference safety checks.
/// TODO(05-SAFETY.md): Replace `_func: &FunctionDecl` with type information from TypedProgram
pub fn check(_cfg: &CFG, _func: &FunctionDecl) -> Vec<SafetyError> {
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
