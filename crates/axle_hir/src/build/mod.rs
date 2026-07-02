//! HIR construction helpers — building fresh HIR nodes.
//!
//! Producers (sema's lowering context, post-lowering transforms) mint HIR
//! through these instead of hand-spelling `HirExpr::new(ids.fresh(), …)`,
//! so a fresh id can't be forgotten. Distinct from [`crate::query`] (which
//! reads the HIR) and [`crate::visitor`] (the traversal machinery).

pub mod node_builder;

pub use node_builder::NodeBuilder;
