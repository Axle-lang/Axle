//! Immediate-dominator tree over a control-flow graph — the shared
//! dominance oracle a flow-sensitive sema analysis queries to prove
//! "block A always executes before block B".
//!
//! # Pipeline role
//!
//! The dominance algorithms are language-agnostic graph mechanism and live in
//! the sema kernel; this module re-exports them so a sema analysis names them
//! at `crate::hir_analyses::dominators`. [`super::bounds_redundancy`] builds a
//! function's CFG with [`axle_sema_kernel::cfg::CfgGraph`] and uses the tree
//! to decide when one bounds check dominates — and so can cover — another.

pub use axle_sema_kernel::dominators::*;
