//! Canonical `use`-declaration signature for `Kept`-import de-duplication.
//!
//! The import graph keeps one copy of each distinct stdlib import. The
//! dedup key must be order-independent (`use std::io::{a, b}` and
//! `use std::io::{b, a}` are the same import) and structural, not the
//! `{:?}` Debug of the AST (which would change every key when an unrelated
//! `UseTree`/`UseItem` field is added).

use axle_ast::declaration::{UseItem, UseTree};

/// The sorted set of fully-qualified leaf endpoints (each with its optional
/// `as` alias), joined — a canonical signature independent of group order.
pub(crate) fn canonical_use_sig(prefix: &str, tree: &UseTree) -> String {
    let mut leaves = Vec::new();
    collect_use_leaves(prefix, tree, &mut leaves);
    leaves.sort();
    leaves.join(",")
}

fn collect_use_leaves(prefix: &str, tree: &UseTree, out: &mut Vec<String>) {
    match tree {
        UseTree::Leaf { name, alias, .. } => out.push(join_leaf(prefix, name, alias.as_deref())),
        UseTree::Group(items) => {
            for item in items {
                match item {
                    UseItem::Leaf { name, alias, .. } => {
                        out.push(join_leaf(prefix, name, alias.as_deref()))
                    }
                    UseItem::Nested { segment, tree } => {
                        let nested = if prefix.is_empty() {
                            segment.name.clone()
                        } else {
                            format!("{}::{}", prefix, segment.name)
                        };
                        collect_use_leaves(&nested, tree, out);
                    }
                }
            }
        }
    }
}

fn join_leaf(prefix: &str, name: &str, alias: Option<&str>) -> String {
    let base = if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{}::{}", prefix, name)
    };
    match alias {
        Some(a) => format!("{} as {}", base, a),
        None => base,
    }
}
