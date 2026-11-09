//! Layer: L1 — Data / core — types and traits, no side effects.
//! Depends on: axle_common (L1).
//!
//! The manifest also depends on `axle_sema_kernel`, which this prose names but the
//! declaration above does not: a crate mentioned after the declaration is not an
//! edge the declaration states, so the gate must still reject it.
pub fn nothing() {}
