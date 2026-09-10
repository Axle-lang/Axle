//! `TypeAliasDecl` → `HirTypeDef::Alias` lowering.

use axle_ast::declaration::TypeAliasDecl;
use axle_diagnostics::Span;
use axle_hir::HirTypeDef;

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;

pub(in crate::hir_builder) fn alias_def(
    ctx: &mut LowerCtx,
    decl: &TypeAliasDecl,
    span: Span,
) -> HirTypeDef {
    HirTypeDef::Alias {
        name: decl.name.clone(),
        target: resolve_type(ctx, &decl.target, span),
        span,
    }
}
