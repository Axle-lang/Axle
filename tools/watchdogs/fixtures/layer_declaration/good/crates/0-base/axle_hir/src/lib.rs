//! Layer: L1 — Data / core — types and traits, no side effects.
//! Depends on: axle_common (L1), axle_sema_kernel (L0).
//!
//! Both manifest edges are named, and the dev-dependency on `axle_parser` is
//! deliberately absent: a test edge is not a layering edge.
pub fn nothing() {}
