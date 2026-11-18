//! The root binding behind a place projection chain.
//!
//! The walk lives in `axle_hir` beside the write classification that projects
//! through it ([`axle_hir::ExprWrite::binding`]); this module keeps the path
//! the fact readers import.

pub use axle_hir::{root_binding_of_expr, root_binding_of_lvalue, RootBinding};
