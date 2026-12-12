//! Layer: L0 — Vocabulary — what every phase names; depends on no tree.
//! Depends on: nothing in-workspace.
//!
//! Source positions — Layer 1 (L1 DOMAIN).
//!
//! Single source of truth for "where did this node come from":
//!
//! - [`Span`] — three-variant enum (`Source` / `Inherited` / `RuntimeSynth`)
//!   that encodes *why* a HIR node carries the span it does, rather than a
//!   sentinel value and a flag a reader has to interpret.
//! - [`SourceMap`] / [`SourceId`] / [`SourceFile`] — the byte offsets and the
//!   `(offset) → (line, column)` machinery, colocated with [`Span`] so position
//!   arithmetic has one home, plus the LSP position conversions an editor
//!   consumes ([`LspPosition`] / [`LspRange`]).
//!
//! These primitives live in their own L1 crate so every phase produces and
//! consumes the same `Span`; consumers import it from `axle_diagnostics`
//! directly — `axle_common` does not re-export it. A phase's error type
//! (`SemanticError`, `CodegenError`, `ParseError`) carries the diagnostic
//! shape, each in its own crate.

pub mod source;
pub mod span;

pub use source::{Location, LspPosition, LspRange, SourceFile, SourceId, SourceMap};
pub use span::{SourceSpan, Span, SyntheticReason};
