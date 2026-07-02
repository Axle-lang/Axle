//! Shared foundation for the post-lowering sema passes — the floor the
//! analyses (`hir_analyses`), transforms (`hir_passes`), and checks
//! (`hir_checks`) stand on *before* they reach the language-agnostic L0
//! scheduler (`axle_sema_kernel`).
//!
//! The lowering half of sema already has a mature carrier
//! (`hir_builder::ctx::LowerCtx` / `FunctionCtx` / `tables::IdTable`); the
//! pass half did not, so safety-critical facts — most dangerously "does
//! this callee retain / consume its argument" — were re-derived
//! independently per pass, a silent drift channel. This module holds the
//! single source each pass reads down into instead of cloning sideways.
//!
//! Modules:
//! - [`ownership_facts`] — [`ownership_facts::OwnershipFacts`]: the one
//!   call-target → `FunctionId` resolver + per-parameter `own` ownership
//!   table, built once from the program.
//! - [`string_facts`] — the shared owned-`String` producer predicate.
//! - [`local_collect`] — walk-a-subtree local read/write collectors.
//! - [`node_builder`] — the [`node_builder::NodeBuilder`] fresh-node maker
//!   trait a transform carrier implements.

pub(crate) mod local_collect;
pub(crate) mod node_builder;
pub(crate) mod ownership_facts;
pub(crate) mod probes;
pub(crate) mod string_facts;
