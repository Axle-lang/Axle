/// Type Inference Module (Phase 3 — Enhanced)
///
/// Refactored type inference with explicit error handling and no silent fallbacks.

pub mod field_access;
pub mod binary_ops;

pub use field_access::infer_field_type;
pub use binary_ops::check_binary_op;
