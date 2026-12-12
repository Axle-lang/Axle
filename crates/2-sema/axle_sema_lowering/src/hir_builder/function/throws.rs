//! The `throws` clause of a declaration, resolved to `HirType`s.
//!
//! Its own module because it is not part of building a function: a trait
//! method, a constructor and a free function all declare an error set, and none
//! of them goes through [`super::builder::HirFunctionBuilder`] to do it.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::types::AxleType;

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;

/// Resolve a `throws` clause list to `HirType`s.
pub(in super::super) fn resolve_throws(
    ctx: &mut LowerCtx,
    throws: &[AxleType],
    span: Span,
) -> Vec<HirType> {
    throws.iter().map(|t| resolve_type(ctx, t, span)).collect()
}
