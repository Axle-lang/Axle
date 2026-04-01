//! Bounds checking: verify array indices are within bounds.
//!
//! Algorithm:
//! 1. For each array indexing expression `arr[idx]`
//! 2. If array size is statically known and index is constant
//! 3. Check that `0 <= idx < size`

use crate::cfg::CFG;
use crate::error::SafetyError;
use axle_ast::FunctionDecl;

/// Check for array bounds violations in a function.
pub fn check(_cfg: &CFG, _func: &FunctionDecl) -> Vec<SafetyError> {
    // Placeholder for future implementation
    // Full implementation would:
    // 1. Traverse AST looking for IndexAccess expressions
    // 2. Extract array size (if static)
    // 3. Extract index value (if constant)
    // 4. Validate: 0 <= index < size
    Vec::new()
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_bounds_checking() {
        // Placeholder test
        assert!(true);
    }
}
