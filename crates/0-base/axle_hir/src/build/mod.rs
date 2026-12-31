//! HIR construction helpers — building fresh HIR nodes.
//!
//! Producers (sema's lowering context, post-lowering transforms) mint HIR
//! through these instead of hand-spelling `HirExpr::new(ids.fresh(), …)`,
//! so a fresh id can't be forgotten. Distinct from [`crate::query`] (which
//! reads the HIR) and [`crate::visitor`] (the traversal machinery).

pub mod id_refresh;
mod implicit_cast;
pub mod node_builder;
pub mod param_rename;
mod read_back;
pub mod release;
pub mod splice;
pub mod type_id_rewrite;

pub use id_refresh::{
    refresh_block_ids, refresh_block_ids_mapped, refresh_stmt_ids, refresh_stmt_ids_mapped,
    refresh_subtree_ids, refresh_subtree_ids_mapped, NodeIdRemap,
};
pub use node_builder::NodeBuilder;
pub use param_rename::ParamRename;
pub use release::{HeldValue, Release};
pub use splice::{splice_expr, splice_stmts, LeafAction, LocalRename, PositionalArgs, SpliceMap};
pub use type_id_rewrite::HirTypeIdRewrite;
