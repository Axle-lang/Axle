//! Layer: L2 — Analysis — the vocabulary both halves of semantic analysis speak.
//! Depends on: axle_ast (L1), axle_common (L1), axle_diagnostics (L1), axle_hir (L1), axle_sema_kernel (L0).
//!
//! The lowering and the passes over the HIR are two crates that must not see
//! each other, and three things belong to both:
//!
//! - [`error`] — the phase's one diagnostic type, its codes and its message
//!   factories;
//! - [`assignability`] — whether a value of one type enters a slot of another;
//! - [`int_eval`] — the value of a literal integer expression, under the
//!   overflow policy the lowering refuses with and the folding pass keeps.
//!
//! Entry: resolved `HirType`s and HIR expressions. Exit: an answer or a
//! diagnostic value. Nothing here walks a program or holds state.

// Module docs use a hanging-indent style for list items where
// continuation lines align past the bullet column.
#![allow(clippy::doc_overindented_list_items)]

pub mod assignability;
pub mod error;
pub mod int_eval;

pub use error::{ErrorCode, NameKind, SemanticError, SemanticErrorData};
