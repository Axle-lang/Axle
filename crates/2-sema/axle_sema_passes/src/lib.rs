//! Layer: L2 — Analysis — pure functions over the L1 structures.
//! Depends on: axle_common (L0), axle_diagnostics (L0), axle_hir (L1), axle_hir_core (L0), axle_sema_facts (L2), axle_sema_decisions (L2), axle_sema_core (L2), axle_interval (L0), axle_sema_kernel (L0), axle_sema_ownership (L2).
//!
//! Everything semantic analysis does to a program once it is HIR: the checks
//! that verify it, the passes that rewrite it, the analyses that stamp the facts
//! codegen reads, and the tables that order them.
//!
//! Entry: a typed, resolved `HirProgram`. Exit: the same program, verified,
//! rewritten and stamped, with the diagnostics it earned. This crate has no
//! edge to the AST and none to the lowering: how the HIR was produced is not
//! something a pass can ask.

// Module docs use a hanging-indent style for list items where
// continuation lines align past the bullet column.
#![allow(clippy::doc_overindented_list_items)]

pub(crate) mod hir_analyses;
pub(crate) mod hir_checks;
pub(crate) mod hir_passes;
pub(crate) mod pass;
pub mod pipeline;

pub(crate) use axle_sema_core::error::SemanticError;
pub(crate) use axle_sema_core::transform::Transform;

pub(crate) use axle_sema_core::assignability;
pub(crate) use axle_sema_core::error;
pub(crate) use axle_sema_core::int_eval;
#[cfg(test)]
mod tests;
