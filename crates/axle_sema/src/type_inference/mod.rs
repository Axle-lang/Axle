/// Type Inference Module (Phase 3 — Enhanced)
///
/// Refactored type inference with explicit error handling and no silent fallbacks.
///
/// Note: The dispatcher for `+` operator (addition vs concatenation) is in `type_infer.rs`
/// at the call site where operand types are known. This keeps the decision logic transparent.

pub mod field_access;
pub mod binary_ops;
pub mod string_ops;

pub use field_access::infer_field_type;
pub use binary_ops::check_binary_op;
pub use string_ops::check_add_op;
