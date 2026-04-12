//! Data race detection: ensure shared variables are protected by locks.
//!
//! Algorithm:
//! 1. Find all `shared` variables
//! 2. Track lock scopes (synchronized blocks, Mutex, etc.)
//! 3. For each write to shared variable, check if inside lock
//! 4. For each read to shared variable (in certain contexts), check if inside lock

use crate::cfg::CFG;
use crate::error::SafetyError;
use axle_ast::FunctionDecl;

/// Check for data race violations in a function.
/// TODO(05-SAFETY.md): Implement shared variable tracking and lock scope analysis.
/// TODO(05-SAFETY.md): Replace `_func: &FunctionDecl` with type information from TypedProgram
pub fn check(_cfg: &CFG, _func: &FunctionDecl) -> Vec<SafetyError> {
    Vec::new()
}
