//! Layer: L2 — Analysis — pure functions over the L1 structures.
//! Depends on: axle_ast (L1), axle_common (L0), axle_diagnostics (L0), axle_hir (L1), axle_hir_exports (L1), axle_hir_core (L0), axle_sema_facts (L2), axle_sema_core (L2), axle_interval (L0), axle_sema_kernel (L0).
//!
//! The elaboration: an AST becomes a typed, resolved `HirProgram`.
//!
//! This is the one crate of semantic analysis that reads the AST. It resolves
//! names and types, types every expression, selects overloads, instantiates
//! generics and the stdlib classes, places the coercions, and refuses a
//! program that is not well typed. The HIR it produces is already typed: no
//! later crate has an untyped form to fill in.
//!
//! Entry: one `axle_ast::program::Program` per crate of the build. Exit: the program's
//! HIR and the diagnostics lowering earned. This crate has no edge to the
//! passes that run on the result.

// Module docs use a hanging-indent style for list items where
// continuation lines align past the bullet column.
#![allow(clippy::doc_overindented_list_items)]

pub(crate) mod hir_builder;
pub mod lowering;

pub(crate) use axle_sema_core::error::SemanticError;

pub(crate) use axle_sema_core::assignability;
pub(crate) use axle_sema_core::error;
pub(crate) use axle_sema_core::int_eval;

#[cfg(test)]
mod tests;
