//! `EnumDecl` → `HirTypeDef::Enum` lowering.
//!
//! Filename is `enum_.rs` because `enum` is a Rust keyword.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;
use axle_ast::declaration::EnumDecl;
use axle_diagnostics::Span;
use axle_hir::{HirEnumVariant, HirTypeDef};

pub(in crate::hir_builder) fn enum_def(
    ctx: &mut LowerCtx,
    decl: &EnumDecl,
    span: Span,
) -> HirTypeDef {
    // Diagnose duplicate variant names. Without this `scoped_path`
    // would silently bind to the first occurrence and the others
    // become unreachable.
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for v in &decl.variants {
        if !seen.insert(v.name.as_str()) {
            ctx.err(SemanticError::duplicate_enum_variant(
                &decl.name, &v.name, v.span,
            ));
        }
    }
    let variants = decl
        .variants
        .iter()
        .map(|v| HirEnumVariant {
            name: v.name.clone(),
            fields: v
                .fields
                .iter()
                .map(|t| resolve_type(ctx, t, v.span))
                .collect(),
            span: v.span,
        })
        .collect();
    HirTypeDef::Enum {
        name: decl.name.clone(),
        variants,
        span,
    }
}
