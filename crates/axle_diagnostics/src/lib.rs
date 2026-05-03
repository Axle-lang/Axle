//! Diagnostics — Layer 1 (L1 DOMAIN).
//!
//! Single source of truth for everything diagnostic-shaped:
//!
//! - [`Span`] — three-variant enum (`Source` / `Inherited` / `RuntimeSynth`)
//!   that encodes *why* a HIR node carries the span it does. Replaces the
//!   former `axle_common::span::Span` struct (which had a `dummy()`
//!   sentinel and an ambiguous `is_synthetic` flag).
//! - [`SourceMap`] / [`SourceId`] / [`SourceFile`] — moved here from
//!   `axle_common::source` so the diagnostics renderer is colocated with
//!   the position machinery.
//! - [`Diagnostic`] / [`Severity`] / [`ErrorCode`] — phase-agnostic
//!   diagnostic shape. Replaces the per-phase `XxxError` enums during
//!   the rearchitecture migration.
//!
//! These primitives live in their own L1 crate so every phase consumes the
//! same `Diagnostic` and `Span` types. `axle_common` re-exports them for
//! back-compat with existing call sites.

pub mod code;
pub mod diagnostic;
pub mod source;
pub mod span;

pub use code::ErrorCode;
pub use diagnostic::{DiagResult, Diagnostic, Severity};
pub use source::{Location, LspPosition, LspRange, SourceFile, SourceId, SourceMap};
pub use span::{SourceSpan, Span, SyntheticReason};
