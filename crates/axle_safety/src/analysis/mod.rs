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

pub(crate) mod auto_defer;
pub(crate) mod bounds_checking;
pub(crate) mod data_race;
pub(crate) mod double_free;
pub(crate) mod escape;
pub(crate) mod expr_walker;
pub(crate) mod null_safety;
pub(crate) mod use_after_free;

pub(crate) use self::escape::EscapeAnalysis;
