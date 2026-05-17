//! Shared numeric / structural limits used across compiler phases.
//!
//! Lives in L1 so sema and codegen can pin the same arbitrary bounds
//! (e.g. inheritance-chain depth) without duplicating literals.

/// Depth limit for walking a class `base` chain before bailing on a
/// cyclic or malformed HIR. 64 is arbitrary-but-generous: no real
/// inheritance chain reaches it, and a poisoned HIR can't spin
/// forever.
///
/// Honoured by sema (`assignability::is_subclass_of`,
/// `checks::exception_check`) and by codegen (`expr::rtti` walk).
pub const MAX_INHERITANCE_DEPTH: usize = 64;
