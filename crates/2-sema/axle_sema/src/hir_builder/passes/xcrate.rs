//! Cross-crate `use <dep>::…;` resolution for the pre-registration pass.
//!
//! When a `use` path's root names a declared dependency, each imported
//! leaf is resolved against that crate's export table and bound under its
//! local alias in the current crate's name maps — so the ordinary
//! `lookup_function` / `lookup_type` resolvers find it, the crate
//! boundary having dissolved into the one merged program. A missing or
//! non-`pub` item surfaces E0036 / E0028.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::exports::CrateItem;
use axle_ast::declaration::{UseItem, UseTree};
use axle_diagnostics::Span;

/// Resolve a cross-crate `use <dep>::…;` against the dependency's
/// exports. The caller has already confirmed `dep_alias` is a declared
/// dependency of the current crate.
pub(super) fn register_xcrate_use(ctx: &mut LowerCtx, dep_alias: &str, tree: &UseTree, span: Span) {
    let mut leaves = Vec::new();
    collect_use_leaves(tree, &mut leaves);
    for (local, item) in leaves {
        match ctx.resolve_crate_item(dep_alias, &item) {
            Some(CrateItem::Function(fid)) => ctx.naming.ids.insert_function(local, fid),
            Some(CrateItem::Type(tid)) => ctx.naming.ids.insert_type(local, tid),
            // A `pub` global exists but has no cross-crate export representation:
            // the real limitation, surfaced here at the *actual* import site (an
            // intra-crate `pub const` never reaches this path).
            Some(CrateItem::Global) => {
                ctx.errors
                    .push(SemanticError::cross_crate_pub_global_unsupported(
                        &item, span,
                    ))
            }
            Some(CrateItem::Private) => ctx
                .errors
                .push(SemanticError::crate_item_not_public(dep_alias, &item, span)),
            // `Missing`, or `None` (export entry absent) → item-not-found.
            // Enumerated (no bare `_`) so a new `CrateItem` variant breaks
            // this match rather than silently resolving to "not found".
            Some(CrateItem::Missing) | None => ctx
                .errors
                .push(SemanticError::crate_item_not_found(dep_alias, &item, span)),
        }
    }
}

/// Collect every leaf of a `use` tree as `(local alias, item name)`.
/// Intermediate path segments inside a group are dropped: a dependency's
/// items live in its flat per-crate namespace, so only the leaf name
/// keys the cross-crate lookup.
pub(in crate::hir_builder) fn collect_use_leaves(tree: &UseTree, out: &mut Vec<(String, String)>) {
    match tree {
        UseTree::Leaf { name, alias, .. } => {
            out.push((alias.clone().unwrap_or_else(|| name.clone()), name.clone()));
        }
        UseTree::Group(items) => {
            for item in items {
                match item {
                    UseItem::Leaf { name, alias, .. } => {
                        out.push((alias.clone().unwrap_or_else(|| name.clone()), name.clone()));
                    }
                    UseItem::Nested { tree, .. } => collect_use_leaves(tree, out),
                }
            }
        }
    }
}
