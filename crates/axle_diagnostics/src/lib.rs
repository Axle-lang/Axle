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
//! Vague 1 of the rearchitecture (see `.claude/audit/AXLE_REARCHITECTURE.md`
//! §5.1 and `AXLE_PROTOTYPE_CODE.md`) extracts these primitives into their
//! own L1 crate so every phase consumes the same `Diagnostic` and `Span`
//! types. `axle_common` now re-exports them for back-compat with the
//! ~370 existing call sites.

pub mod code;
pub mod diagnostic;
pub mod source;
pub mod span;

pub use code::ErrorCode;
pub use diagnostic::{DiagResult, Diagnostic, Severity};
pub use source::{Location, LspPosition, LspRange, SourceFile, SourceId, SourceMap};
pub use span::{SourceSpan, Span, SyntheticReason};
