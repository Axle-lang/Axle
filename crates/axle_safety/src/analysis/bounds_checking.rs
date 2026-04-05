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
/// TODO(05-SAFETY.md): Implement static bounds checking for constant indices and array sizes.
/// TODO(05-SAFETY.md): Replace `_func: &FunctionDecl` with type information from TypedProgram
pub fn check(_cfg: &CFG, _func: &FunctionDecl) -> Vec<SafetyError> {
    Vec::new()
}
