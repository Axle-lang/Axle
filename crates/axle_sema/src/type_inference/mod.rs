/// Type Inference Module (Phase 3 — Enhanced)
///
/// Refactored type inference with explicit error handling and no silent fallbacks.

pub mod field_access;

pub use field_access::infer_field_type;
