//! Which of `axle_runtime`'s top-level modules one file names — the edge half
//! of [`super::runtime_module_graph`], which decides who owns the file.
//!
//! A mention is every production `crate::<module>`: a `use` tree and a path in
//! an expression, a type or a macro body alike, since a call-site path is the
//! same dependency spelled where it is used. A `super::` chain is the same
//! mention when it climbs to the crate root: the file of a top-level module —
//! `#[path]`-wired or not — sits one step below it, so its `super::b` *is*
//! `crate::b`; a file nested deeper needs one more `super` per level, and a
//! shorter chain stays inside its own module.
//!
//! Entry: one parsed file and its depth below the crate root. Exit: the heads
//! it names at the root, with the line of each. Comments and test-gated items
//! name nothing.

use proc_macro2::{TokenStream, TokenTree};
use syn::visit::{self, Visit};

use super::{impl_item_is_test_gated, item_is_test_gated, line_of};
use crate::corpus::SourceFile;

/// The path keyword naming the crate root.
const CRATE_KEYWORD: &str = "crate";

/// The path keyword climbing one module.
const SUPER_KEYWORD: &str = "super";

/// One crate-root `<head>` written in a file.
pub(super) struct Mention {
    pub line: usize,
    pub head: String,
}

/// Every crate-root `<head>` a file names in production code, the file sitting
/// `depth` `super` steps below the root.
pub(super) fn mentions(file: &SourceFile, depth: usize) -> Vec<Mention> {
    let mut found = CrateMentions {
        out: Vec::new(),
        depth,
    };
    visit::visit_file(&mut found, &file.ast);
    found.out
}

struct CrateMentions {
    out: Vec<Mention>,
    /// The `super` steps from the module being walked to the crate root — the
    /// file's own depth, plus one inside each inline `mod { … }`.
    depth: usize,
}

/// Whether a `use` walk has reached the crate root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UseWalk {
    /// Not there yet: `crate::` reaches it, and so does a chain of this many
    /// more `super::`.
    Outside(usize),
    /// At the root: the next name is a module of this crate.
    BelowCrate,
}

/// The name a path reaches at the crate root: the segment after a leading
/// `crate`, or after exactly `depth` leading `super`s. A shorter `super` chain
/// stays inside the module, and a longer one would climb past the root.
fn root_head<'a>(
    mut idents: impl Iterator<Item = &'a syn::Ident>,
    depth: usize,
) -> Option<&'a syn::Ident> {
    let mut current = idents.next()?;
    if *current == CRATE_KEYWORD {
        return idents.next();
    }
    let mut supers = 0;
    while *current == SUPER_KEYWORD {
        supers += 1;
        current = idents.next()?;
    }
    (supers > 0 && supers == depth).then_some(current)
}

impl<'ast> Visit<'ast> for CrateMentions {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        visit::visit_impl_item(self, item);
    }

    /// An inline module's body is one `super` step further from the root.
    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        self.depth = self.depth.saturating_add(1);
        visit::visit_item_mod(self, module);
        self.depth = self.depth.saturating_sub(1);
    }

    /// A `use` tree holds no `syn::Path`, so it is read here by its own shape.
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let line = line_of(item.use_token.span);
        for head in use_heads(&item.tree, UseWalk::Outside(self.depth)) {
            self.out.push(Mention { line, head });
        }
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let idents = path.segments.iter().map(|segment| &segment.ident);
        if let Some(head) = root_head(idents, self.depth) {
            self.out.push(Mention {
                line: line_of(head.span()),
                head: head.to_string(),
            });
        }
        visit::visit_path(self, path);
    }

    /// A macro's arguments are opaque tokens to the visitor, and a call-site
    /// path inside `format!` or an `asm!` operand is a dependency like any other.
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        crate_heads_in(mac.tokens.clone(), self.depth, &mut self.out);
        visit::visit_macro(self, mac);
    }
}

/// The first segment at the crate root of each name a `use` tree imports. A
/// group's items each start from where the group does, and a rename's left side
/// is the name that counts.
fn use_heads(tree: &syn::UseTree, walk: UseWalk) -> Vec<String> {
    match (tree, walk) {
        (syn::UseTree::Path(path), UseWalk::BelowCrate) => vec![path.ident.to_string()],
        (syn::UseTree::Path(path), UseWalk::Outside(_)) if path.ident == CRATE_KEYWORD => {
            use_heads(&path.tree, UseWalk::BelowCrate)
        }
        (syn::UseTree::Path(path), UseWalk::Outside(to_root)) if path.ident == SUPER_KEYWORD => {
            match to_root {
                0 => Vec::new(),
                1 => use_heads(&path.tree, UseWalk::BelowCrate),
                more => use_heads(&path.tree, UseWalk::Outside(more - 1)),
            }
        }
        (syn::UseTree::Name(name), UseWalk::BelowCrate) => vec![name.ident.to_string()],
        (syn::UseTree::Rename(rename), UseWalk::BelowCrate) => vec![rename.ident.to_string()],
        (syn::UseTree::Group(group), _) => group
            .items
            .iter()
            .flat_map(|item| use_heads(item, walk))
            .collect(),
        (syn::UseTree::Path(_), UseWalk::Outside(_))
        | (syn::UseTree::Name(_) | syn::UseTree::Rename(_), UseWalk::Outside(_))
        | (syn::UseTree::Glob(_), _) => Vec::new(),
    }
}

/// Every `crate :: name`, and every `super :: … :: name` chain of exactly
/// `depth` steps, in a token stream, groups included. A `$crate` is a macro's
/// own crate and names no module of this one.
fn crate_heads_in(tokens: TokenStream, depth: usize, out: &mut Vec<Mention>) {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    for (at, token) in tokens.iter().enumerate() {
        let head_at = match token {
            TokenTree::Group(group) => {
                crate_heads_in(group.stream(), depth, out);
                continue;
            }
            TokenTree::Ident(ident) if ident == CRATE_KEYWORD => {
                if punct_before(&tokens, at, '$') || !path_sep_at(&tokens, at + 1) {
                    continue;
                }
                at + 3
            }
            // Only a chain's first `super` starts a walk; the others are
            // reached from it.
            TokenTree::Ident(ident)
                if ident == SUPER_KEYWORD && !punct_before(&tokens, at, ':') =>
            {
                let mut cursor = at;
                let mut supers = 0;
                while ident_at(&tokens, cursor, SUPER_KEYWORD) && path_sep_at(&tokens, cursor + 1) {
                    supers += 1;
                    cursor += 3;
                }
                if supers == 0 || supers != depth {
                    continue;
                }
                cursor
            }
            TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => continue,
        };
        if let Some(TokenTree::Ident(head)) = tokens.get(head_at) {
            out.push(Mention {
                line: line_of(head.span()),
                head: head.to_string(),
            });
        }
    }
}

/// Whether the token right before `at` is `wanted`.
fn punct_before(tokens: &[TokenTree], at: usize, wanted: char) -> bool {
    at > 0 && punct_at(tokens, at - 1, wanted)
}

fn punct_at(tokens: &[TokenTree], at: usize, wanted: char) -> bool {
    matches!(tokens.get(at), Some(TokenTree::Punct(p)) if p.as_char() == wanted)
}

fn ident_at(tokens: &[TokenTree], at: usize, wanted: &str) -> bool {
    matches!(tokens.get(at), Some(TokenTree::Ident(i)) if i == wanted)
}

/// Whether a `::` starts at `at`.
fn path_sep_at(tokens: &[TokenTree], at: usize) -> bool {
    punct_at(tokens, at, ':') && punct_at(tokens, at + 1, ':')
}
