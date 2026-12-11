//! Layer: L2 — Analysis — the vocabulary both halves of semantic analysis speak.
//! Depends on: axle_common (L0), axle_diagnostics (L0), axle_hir (L1), axle_hir_core (L0), axle_sema_kernel (L0), axle_sema_ownership (L2).
//!
//! The lowering and the passes over the HIR are two crates that must not see
//! each other, and five things belong to both:
//!
//! - [`error`] — the phase's one diagnostic type, its codes and its message
//!   factories;
//! - [`assignability`] — whether a value of one type enters a slot of another;
//! - [`int_eval`] — the value of a literal integer expression, under the
//!   overflow policy the lowering refuses with and the folding pass keeps;
//! - [`options`] — the choices a caller makes for a run, which the lowering
//!   and the pass pipeline both gate on;
//! - [`transform`] — the names of the rewriting passes, the vocabulary a caller
//!   disables one in and a pass table schedules one under.
//!
//! Entry: resolved `HirType`s and HIR expressions. Exit: an answer or a
//! diagnostic value. Nothing here walks a program or holds state.

// Module docs use a hanging-indent style for list items where
// continuation lines align past the bullet column.
#![allow(clippy::doc_overindented_list_items)]

pub mod assignability;
pub mod error;
pub mod int_eval;
pub mod options;
pub mod transform;

pub use error::{ErrorCode, NameKind, SemanticError, SemanticErrorData};
