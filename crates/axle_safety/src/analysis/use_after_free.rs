//! Use-after-free detection: detect when freed pointers are used.
//!
//! Algorithm:
//! 1. Build CFG from function
//! 2. For each pointer variable, track state through CFG
//! 3. Detect uses of Freed or MaybeFreed pointers
//!
//! Pointer states:
//! - Uninitialized: not yet allocated
//! - Alive: allocated and usable
//! - Freed: explicitly freed (via free() or defer)
//! - MaybeFreed: freed in some paths but not others

use crate::cfg::CFG;
use crate::error::SafetyError;
use axle_ast::FunctionDecl;

/// State of a pointer variable during execution.
/// TODO(05-SAFETY.md): Needed when check() is implemented for dataflow analysis.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PointerState {
    Uninitialized,
    Alive,
    Freed,
    MaybeFreed,
}

impl PointerState {
    #[allow(dead_code)]
    fn merge(self, other: PointerState) -> PointerState {
        match (self, other) {
            (a, b) if a == b => a,
            (PointerState::Uninitialized, other) | (other, PointerState::Uninitialized) => other,
            _ => PointerState::MaybeFreed,
        }
    }

    #[allow(dead_code)]
    fn is_unsafe(self) -> bool {
        matches!(self, PointerState::Freed | PointerState::MaybeFreed)
    }
}

/// Check for use-after-free violations in a function.
/// TODO(05-SAFETY.md): Implement dataflow-based UAF detection using CFG + escape results.
pub fn check(
    _cfg: &CFG,
    _func: &FunctionDecl,
    _escape_results: &crate::analysis::EscapeAnalysis,
) -> Vec<SafetyError> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pointer_state_merge_same() {
        let state = PointerState::Alive;
        assert_eq!(state.merge(PointerState::Alive), PointerState::Alive);
    }

    #[test]
    fn test_pointer_state_merge_different() {
        assert_eq!(
            PointerState::Alive.merge(PointerState::Freed),
            PointerState::MaybeFreed
        );
    }

    #[test]
    fn test_pointer_state_merge_with_uninitialized() {
        assert_eq!(
            PointerState::Uninitialized.merge(PointerState::Alive),
            PointerState::Alive
        );
    }

    #[test]
    fn test_pointer_state_is_unsafe() {
        assert!(!PointerState::Uninitialized.is_unsafe());
        assert!(!PointerState::Alive.is_unsafe());
        assert!(PointerState::Freed.is_unsafe());
        assert!(PointerState::MaybeFreed.is_unsafe());
    }
}
