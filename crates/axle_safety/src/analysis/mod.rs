//! Safety analyses for memory safety checking.
//!
//! Each module implements one of the 7 safety analyses:
//! - auto_defer: Insert defer free() for non-escaping allocations
//! - escape: Determine if pointers escape scope
//! - use_after_free: Detect use-after-free violations
//! - double_free: Detect double-free violations
//! - null_safety: Check null pointer dereferences
//! - bounds_checking: Validate array indices
//! - data_race: Detect shared variable races

pub mod auto_defer;
pub mod bounds_checking;
pub mod data_race;
pub mod double_free;
pub mod escape;
pub mod null_safety;
pub mod use_after_free;

// Re-export for convenience
pub use self::escape::EscapeAnalysis;
