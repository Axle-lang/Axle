//! Double-free detection: prevent pointers from being freed twice.

use crate::cfg::CFG;
use crate::error::SafetyError;
use axle_ast::FunctionDecl;

/// Check for double-free violations in a function.
/// TODO(05-SAFETY.md): Implement free statement tracking to detect multiple deallocations.
/// TODO(05-SAFETY.md): Replace `_func: &FunctionDecl` with type information from TypedProgram
pub fn check(_cfg: &CFG, _func: &FunctionDecl) -> Vec<SafetyError> {
    Vec::new()
}
