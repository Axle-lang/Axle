//! The module tree of every workspace crate, read with `syn`: which module
//! paths exist, and which names each module defines.
//!
//! It is a closed set in the sense [`crate::universe`] demands — the source
//! enumerates it — so a backticked `hir_builder::annotation::read` can be held
//! to it (`checks::module_paths`). A module is followed the way rustc follows
//! it: `mod x;` to `x.rs` or `x/mod.rs` beside the declaring file, `#[path]`
//! honoured, inline `mod x { … }` recursed into.
//!
//! A module's names are its items (functions, types, traits, constants,
//! statics, `macro_rules!`), the associated items of the `impl` blocks it
//! holds — a page writes `moved_out::collect_moved_out` for a method as
//! readily as for a free function — and the names a `pub use` re-exports.
//!
//! Which way conservative runs: towards silence. A module whose names cannot
//! all be read — one that expands an item macro (`include!`, a generator), or
//! re-exports a glob — is **opaque**, and every name is taken to exist in it;
//! a file `syn` cannot parse is opaque too. An unread name costs a missed
//! finding; a false one costs the gate.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use syn::{ForeignItem, ImplItem, Item, UseTree, Visibility};

use crate::manifests::workspace_manifests;

/// One module: the modules nested in it and the names it defines.
#[derive(Debug, Default)]
pub struct Module {
    /// The module path, crate name first.
    path: Vec<String>,
    children: BTreeMap<String, usize>,
    names: BTreeSet<String>,
    /// Some names come from something this reader does not expand.
    opaque: bool,
}

impl Module {
    /// The child module called `name`.
    pub fn child(&self, name: &str) -> Option<usize> {
        self.children.get(name).copied()
    }

    /// Whether the module may define `name` — certainly, or because it is
    /// opaque.
    pub fn may_define(&self, name: &str) -> bool {
        self.opaque || self.names.contains(name)
    }

    /// Whether the module may define a name starting with `prefix`: a family
    /// a page writes as `labels::LL_VEC_`.
    pub fn may_define_family(&self, prefix: &str) -> bool {
        self.opaque || self.names.iter().any(|n| n.starts_with(prefix))
    }

    /// Whether the module defines `name`, opacity notwithstanding.
    ///
    /// An item macro — `include!`, a generator — adds *names* to a module; it
    /// does not hide the modules that module declares. So opacity excuses a
    /// name that ends a path, and never a segment in the middle of one: a
    /// reader writing `crate::mem::shared_obj` for a crate whose modules are
    /// declared flat is wrong about `mem`, and no macro makes that true.
    pub fn defines(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// [`Self::defines`] for a family prefix.
    pub fn defines_family(&self, prefix: &str) -> bool {
        self.names.iter().any(|n| n.starts_with(prefix))
    }

    /// Whether this module's names were only partly read.
    pub fn is_opaque(&self) -> bool {
        self.opaque
    }
}

/// Every module of every workspace crate.
#[derive(Debug, Default)]
pub struct ModuleTree {
    modules: Vec<Module>,
    /// Crate name → its root module.
    roots: BTreeMap<String, usize>,
    /// Module name → every module of that name, in any crate at any depth.
    by_name: BTreeMap<String, Vec<usize>>,
    /// Every dependency a manifest names that is not a workspace crate: a
    /// path starting with one is another crate's, not this tree's.
    external: BTreeSet<String>,
}

impl ModuleTree {
    /// Read every crate under `repo/crates` whose `src/` holds a `lib.rs` or
    /// a `main.rs`.
    pub fn scan(repo: &Path) -> Self {
        let mut tree = Self::default();
        let manifests = workspace_manifests(repo);
        for manifest in &manifests {
            tree.external.extend(manifest.dependencies.iter().cloned());
        }
        for manifest in manifests {
            let Some(name) = manifest.name else {
                continue;
            };
            let dir = manifest.dir.as_path();
            // Both roots a crate compiles from, read into one module: a crate
            // with a library and a program declares modules in each.
            let src = dir.join("src");
            let entries: Vec<PathBuf> = [src.join("lib.rs"), src.join("main.rs")]
                .into_iter()
                .filter(|file| file.is_file())
                .collect();
            if entries.is_empty() {
                continue;
            }
            let root = tree.add(vec![name.clone()]);
            tree.roots.insert(name, root);
            for file in entries {
                tree.read_file(root, &file, &src);
            }
            tree.read_build_script(root, dir);
        }
        let workspace: BTreeSet<String> = tree.roots.keys().cloned().collect();
        tree.external.retain(|name| !workspace.contains(name));
        tree
    }

    /// Whether `name` is a crate this workspace depends on but does not hold.
    pub fn is_external(&self, name: &str) -> bool {
        self.external.contains(name)
    }

    /// The module at `index`.
    pub fn module(&self, index: usize) -> &Module {
        &self.modules[index]
    }

    /// The root module of crate `name`.
    pub fn crate_root(&self, name: &str) -> Option<usize> {
        self.roots.get(name).copied()
    }

    /// Every module called `name`.
    pub fn named(&self, name: &str) -> &[usize] {
        self.by_name.get(name).map_or(&[], Vec::as_slice)
    }

    /// Whether anything was read — an empty tree checks nothing.
    pub fn is_populated(&self) -> bool {
        !self.roots.is_empty()
    }

    fn add(&mut self, path: Vec<String>) -> usize {
        let index = self.modules.len();
        if let Some(last) = path.last() {
            self.by_name.entry(last.clone()).or_default().push(index);
        }
        self.modules.push(Module {
            path,
            ..Module::default()
        });
        index
    }

    fn add_child(&mut self, parent: usize, name: &str) -> usize {
        if let Some(existing) = self.modules[parent].child(name) {
            return existing;
        }
        let mut path = self.modules[parent].path.clone();
        path.push(name.to_string());
        let child = self.add(path);
        self.modules[parent]
            .children
            .insert(name.to_string(), child);
        child
    }

    /// Mount the modules a crate's `build.rs` declares under the crate, at
    /// the directory their file sits in.
    ///
    /// A build script is its own crate and has no path a page could write,
    /// so pages name its modules by where they live:
    /// `axle_stdlib::build_modules::metadata` for the
    /// `#[path = "build_modules/metadata.rs"] mod metadata;` of
    /// `axle_stdlib/build.rs`. That reading is the one held here.
    fn read_build_script(&mut self, root: usize, crate_dir: &Path) {
        let script = crate_dir.join("build.rs");
        let Some(parsed) = fs::read_to_string(&script)
            .ok()
            .and_then(|text| syn::parse_file(&text).ok())
        else {
            return;
        };
        for item in &parsed.items {
            let Item::Mod(m) = item else {
                continue;
            };
            let Some((file, children_dir)) = module_file(m, &script, crate_dir) else {
                continue;
            };
            let Ok(relative) = file.strip_prefix(crate_dir) else {
                continue;
            };
            let mut parent = root;
            if let Some(dir) = relative.parent() {
                for segment in dir.iter() {
                    let segment = segment.to_string_lossy();
                    self.modules[parent].names.insert(segment.to_string());
                    parent = self.add_child(parent, &segment);
                }
            }
            let name = m.ident.to_string();
            self.modules[parent].names.insert(name.clone());
            let child = self.add_child(parent, &name);
            self.read_file(child, &file, &children_dir);
        }
    }

    /// Read the module at `index` from `file`; its `mod x;` children live in
    /// `children_dir`.
    fn read_file(&mut self, index: usize, file: &Path, children_dir: &Path) {
        let parsed = fs::read_to_string(file)
            .ok()
            .and_then(|text| syn::parse_file(&text).ok());
        let Some(parsed) = parsed else {
            self.modules[index].opaque = true;
            return;
        };
        self.read_items(index, &parsed.items, file, children_dir);
    }

    fn read_items(&mut self, index: usize, items: &[Item], file: &Path, children_dir: &Path) {
        for item in items {
            match item {
                Item::Mod(m) => {
                    let name = m.ident.to_string();
                    self.modules[index].names.insert(name.clone());
                    let child = self.add_child(index, &name);
                    let nested_dir = children_dir.join(&name);
                    match &m.content {
                        Some((_, inner)) => self.read_items(child, inner, file, &nested_dir),
                        None => match module_file(m, file, children_dir) {
                            Some((child_file, child_dir)) => {
                                self.read_file(child, &child_file, &child_dir)
                            }
                            None => self.modules[child].opaque = true,
                        },
                    }
                }
                Item::Use(u) => {
                    if !matches!(u.vis, Visibility::Inherited) {
                        let module = &mut self.modules[index];
                        use_names(&u.tree, &mut module.names, &mut module.opaque);
                    }
                }
                Item::Impl(i) => {
                    let names = &mut self.modules[index].names;
                    for member in &i.items {
                        match member {
                            ImplItem::Fn(f) => names.insert(f.sig.ident.to_string()),
                            ImplItem::Const(c) => names.insert(c.ident.to_string()),
                            ImplItem::Type(t) => names.insert(t.ident.to_string()),
                            ImplItem::Macro(_) | ImplItem::Verbatim(_) => {
                                self.modules[index].opaque = true;
                                break;
                            }
                            // `ImplItem` is non-exhaustive; nothing else names a
                            // member a path can reach.
                            _ => false,
                        };
                    }
                }
                Item::Macro(m) => match &m.ident {
                    Some(name) => {
                        self.modules[index].names.insert(name.to_string());
                    }
                    None => self.modules[index].opaque = true,
                },
                Item::ForeignMod(f) => {
                    let module = &mut self.modules[index];
                    for foreign in &f.items {
                        let name = match foreign {
                            ForeignItem::Fn(func) => &func.sig.ident,
                            ForeignItem::Static(s) => &s.ident,
                            ForeignItem::Type(t) => &t.ident,
                            // A macro or raw tokens may declare anything, and
                            // `ForeignItem` is non-exhaustive: every name is
                            // taken to exist, as for an item macro.
                            _ => {
                                module.opaque = true;
                                continue;
                            }
                        };
                        module.names.insert(name.to_string());
                    }
                }
                Item::Verbatim(_) => self.modules[index].opaque = true,
                other => {
                    if let Some(name) = item_name(other) {
                        self.modules[index].names.insert(name);
                    }
                }
            }
        }
    }
}

/// The name an ordinary item introduces.
fn item_name(item: &Item) -> Option<String> {
    let ident = match item {
        Item::Fn(f) => &f.sig.ident,
        Item::Struct(s) => &s.ident,
        Item::Enum(e) => &e.ident,
        Item::Trait(t) => &t.ident,
        Item::TraitAlias(t) => &t.ident,
        Item::Type(t) => &t.ident,
        Item::Const(c) => &c.ident,
        Item::Static(s) => &s.ident,
        Item::Union(u) => &u.ident,
        _ => return None,
    };
    Some(ident.to_string())
}

/// The names a `use` tree brings in; a glob makes the module opaque.
fn use_names(tree: &UseTree, names: &mut BTreeSet<String>, opaque: &mut bool) {
    match tree {
        UseTree::Path(p) => use_names(&p.tree, names, opaque),
        UseTree::Name(n) if n.ident != "self" => {
            names.insert(n.ident.to_string());
        }
        UseTree::Name(_) => {}
        UseTree::Rename(r) => {
            names.insert(r.rename.to_string());
        }
        UseTree::Glob(_) => *opaque = true,
        UseTree::Group(g) => {
            for item in &g.items {
                use_names(item, names, opaque);
            }
        }
    }
}

/// Where `mod x;` declared in `file` lives, and where its own children do.
fn module_file(m: &syn::ItemMod, file: &Path, children_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let name = m.ident.to_string();
    // A file reached through `#[path]` is read as a `mod.rs` is: its own
    // `mod x;` children sit beside it.
    if let Some(rel) = path_attr(m) {
        let target = file.parent()?.join(rel);
        let dir = target.parent()?.to_path_buf();
        return target.is_file().then_some((target, dir));
    }
    let flat = children_dir.join(format!("{name}.rs"));
    if flat.is_file() {
        return Some((flat, children_dir.join(&name)));
    }
    let nested = children_dir.join(&name).join("mod.rs");
    nested.is_file().then(|| (nested, children_dir.join(&name)))
}

/// The value of a `#[path = "…"]` attribute.
fn path_attr(m: &syn::ItemMod) -> Option<String> {
    m.attrs.iter().find_map(|attr| {
        if !attr.path().is_ident("path") {
            return None;
        }
        let syn::Meta::NameValue(nv) = &attr.meta else {
            return None;
        };
        match &nv.value {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) => Some(s.value()),
            _ => None,
        }
    })
}
