//! `use` declaration spelling — one declaration rebuilt from its path and tree.
//!
//! Entry: a `UseDecl`. Exit: one `Doc` whose braced group breaks one entry per
//! line when it does not fit. The ordering of a run of `use` lines is
//! `uses.rs`, not this module.

use axle_ast::declaration::{UseDecl, UseItem, UseTree};

use crate::doc::Doc;

/// A `use a::b::{c, d as e};` declaration, reconstructed from its path
/// prefix and tree.
///
/// The group is a breakable `Doc`, not a string: a list of imports is the one
/// list a file routinely outgrows the page with, and the author's own wrap
/// must not be joined back into a line nothing could split.
pub(super) fn use_doc(u: &UseDecl) -> Doc {
    let prefix: Vec<String> = u.path.iter().map(|s| s.name.clone()).collect();
    let head = if prefix.is_empty() {
        Vec::new()
    } else {
        vec![Doc::text(format!("{}::", prefix.join("::")))]
    };
    Doc::concat(vec![
        Doc::text("use "),
        Doc::concat(head),
        use_tree_doc(&u.tree),
        Doc::text(";"),
    ])
}

/// Render the tail of a `use` path: a single leaf (with optional alias)
/// or a braced group, broken one entry per line when it does not fit.
fn use_tree_doc(tree: &UseTree) -> Doc {
    match tree {
        UseTree::Leaf { name, alias, .. } => Doc::text(leaf(name, alias)),
        UseTree::Group(items) => {
            let docs: Vec<Doc> = items.iter().map(use_item_doc).collect();
            Doc::concat(vec![
                Doc::text("{"),
                Doc::concat(vec![Doc::SoftLine, Doc::filled(docs, ",")]).indent(),
                Doc::SoftLine,
                Doc::text("}"),
            ])
            .group()
        }
    }
}

/// Render one entry inside a `use` group.
fn use_item_doc(item: &UseItem) -> Doc {
    match item {
        UseItem::Leaf { name, alias, .. } => Doc::text(leaf(name, alias)),
        UseItem::Nested { segment, tree } => Doc::concat(vec![
            Doc::text(format!("{}::", segment.name)),
            use_tree_doc(tree),
        ]),
    }
}

/// `name` or `name as alias`.
fn leaf(name: &str, alias: &Option<String>) -> String {
    match alias {
        Some(a) => format!("{} as {}", name, a),
        None => name.to_string(),
    }
}
