//! Which module each name the crate root imports comes from.
//!
//! A root `use b::Thing;` makes `crate::Thing` a spelling of `crate::b::Thing`
//! for every module below, public or not: privacy follows ancestry, and every
//! module descends from the root. A graph that read only module heads would
//! take a crate that routes its imports through the root for one with no edges.
//!
//! Entry: the parsed crate root and the modules it declares. Exit: a
//! [`RootNames`] answering, for a head a file names at the root, which module
//! it reads. A glob import names nothing here: it is recorded so the caller can
//! refuse a root whose names it cannot attribute.

use std::collections::{BTreeSet, HashMap};

use crate::corpus::SourceFile;
use crate::passes::item_is_test_gated;

/// The path keywords a root `use` may start with before it names a module.
const ROOT_PREFIXES: [&str; 2] = ["crate", "self"];

/// The names the crate root imports from its own modules.
pub(super) struct RootNames {
    /// Imported name → the top-level module it is imported from.
    module_of_name: HashMap<String, String>,
    /// The modules the root imports from with a `*`.
    pub globbed: BTreeSet<String>,
}

impl RootNames {
    /// Read the root's `use` items that start in one of `modules`.
    pub(super) fn of(root: &SourceFile, modules: &BTreeSet<String>) -> Self {
        let mut names = Self {
            module_of_name: HashMap::new(),
            globbed: BTreeSet::new(),
        };
        for item in &root.ast.items {
            if item_is_test_gated(item) {
                continue;
            }
            let syn::Item::Use(import) = item else {
                continue;
            };
            names.read(&import.tree, modules);
        }
        names
    }

    /// The module `head` reads: itself when it is one, the module the root
    /// imports it from otherwise, `None` for a name that is neither.
    pub(super) fn module_named_by<'a>(
        &'a self,
        head: &'a str,
        modules: &BTreeSet<String>,
    ) -> Option<&'a str> {
        match modules.contains(head) {
            true => Some(head),
            false => self.module_of_name.get(head).map(String::as_str),
        }
    }

    /// Follow one root `use` tree down to the module it starts in, then record
    /// the names it brings up from there.
    fn read(&mut self, tree: &syn::UseTree, modules: &BTreeSet<String>) {
        match tree {
            syn::UseTree::Path(path) if ROOT_PREFIXES.iter().any(|p| path.ident == p) => {
                self.read(&path.tree, modules);
            }
            syn::UseTree::Path(path) => {
                let module = path.ident.to_string();
                if modules.contains(&module) {
                    self.record(&path.tree, &module);
                }
            }
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    self.read(item, modules);
                }
            }
            // A bare `use b;` brings up the module itself, which is already a
            // head; a root glob has no module in front of it.
            syn::UseTree::Name(_) | syn::UseTree::Rename(_) | syn::UseTree::Glob(_) => {}
        }
    }

    /// Record every leaf of `tree` as imported from `module`: a rename's new
    /// name is the one the root spells.
    fn record(&mut self, tree: &syn::UseTree, module: &str) {
        match tree {
            syn::UseTree::Path(path) => self.record(&path.tree, module),
            syn::UseTree::Name(name) => self.insert(name.ident.to_string(), module),
            syn::UseTree::Rename(rename) => self.insert(rename.rename.to_string(), module),
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    self.record(item, module);
                }
            }
            syn::UseTree::Glob(_) => {
                self.globbed.insert(module.to_string());
            }
        }
    }

    fn insert(&mut self, name: String, module: &str) {
        self.module_of_name.insert(name, module.to_string());
    }
}
