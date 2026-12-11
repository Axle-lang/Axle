//! The import graph of one crate's top-level modules, read from the syntax
//! tree.
//!
//! Two questions, asked in order. *Which module owns each file?* — `lib.rs`
//! declares the modules, some of them flat names wired to a file in a folder
//! through `#[path]`, so a file counts for the module that owns it and not for
//! the folder it sits in: the runtime's `thread/os_thread.rs` is `os_thread`
//! and its `thread/finish.rs` is `thread_finish`, though both live under
//! `thread/`. *Which modules does a file name?* — [`super::mentions`] answers,
//! given how deep below the crate root the file's module sits, since that depth
//! is what makes a `super::` chain a mention of another module or a step inside
//! its own. A name the crate root re-exports is a mention of the module it
//! comes from ([`super::root_names`]): `crate::Thing` reads `b` as surely as
//! `crate::b::Thing` does.
//!
//! Comments are not an edge, and neither is anything under `#[cfg(test)]` or in
//! a test file.
//!
//! Entry: the corpus and the crate to read. Exit: a [`ModuleGraph`], or `None`
//! when the crate root was not read. A file under `src/` that the module tree
//! does not reach is reported rather than skipped: a graph that silently reads
//! part of the crate certifies the rest.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;

use syn::visit::{self, Visit};

use super::mentions::{mentions, Mention};
use super::root_names::RootNames;
use crate::corpus::{Corpus, SourceFile};
use crate::passes::is_test_gated;

/// The crate a graph is read from, by its repository-relative directory.
#[derive(Debug, Clone, Copy)]
pub(in crate::passes) struct CrateDir {
    pub path: &'static str,
}

impl CrateDir {
    /// The crate's source directory, repository-relative.
    fn src(self) -> String {
        format!("{}/src", self.path)
    }

    /// The file declaring the crate's top-level modules, repository-relative.
    pub(in crate::passes) fn root_file(self) -> String {
        format!("{}/src/lib.rs", self.path)
    }
}

/// Where a file keeps the children it declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildLayout {
    /// Beside the file: a `mod.rs`, or a file loaded by `#[path]`.
    Beside,
    /// In a folder named for the file's stem: every other module file.
    InFolder,
}

/// The module a file belongs to, and how many `super` steps climb from the
/// file's own module to the crate root.
#[derive(Debug, Clone)]
struct Owner {
    module: String,
    depth: usize,
}

/// One `mod name;` declaration with the `#[path]` written on it, and the
/// inline `mod x { … }` blocks it is written inside, outermost first.
struct Declared {
    name: String,
    path: Option<String>,
    inline: Vec<String>,
}

impl Declared {
    /// The `super` steps from the declared module to the module of the file
    /// that declares it: one for the declaration, one per enclosing inline block.
    fn steps_below_file(&self) -> usize {
        self.inline.len().saturating_add(1)
    }
}

/// Where a module's mention of another sits, for the report.
#[derive(Debug, Clone)]
pub(in crate::passes) struct Site {
    pub file: PathBuf,
    pub line: usize,
}

/// One module naming another, and the first place it does.
pub(in crate::passes) struct Edge<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub site: &'a Site,
}

/// The graph: modules, the files no module owns, and the edge sites.
pub(in crate::passes) struct ModuleGraph {
    pub modules: BTreeSet<String>,
    /// Repository-relative paths under `src/` that no declaration reaches.
    pub unreached: Vec<PathBuf>,
    /// The modules the crate root imports from with a `*`: names the graph
    /// cannot attribute, so an edge through one of them is not in it.
    pub globbed: BTreeSet<String>,
    /// How many production files were read for edges.
    pub scanned: usize,
    /// `(from, to)` → the first place `from` names `to`.
    edges: BTreeMap<(String, String), Site>,
}

impl ModuleGraph {
    /// Read `crate_dir`'s graph out of the corpus, or `None` when the crate root
    /// is not in it.
    pub(in crate::passes) fn of(corpus: &Corpus, crate_dir: CrateDir) -> Option<Self> {
        let src_dir = crate_dir.src();
        let crate_root = crate_dir.root_file();
        let files: HashMap<String, &SourceFile> = corpus
            .files
            .iter()
            .map(|f| (normalized(f), f))
            .filter(|(path, _)| path.starts_with(&src_dir))
            .collect();
        let root = files.get(&crate_root)?;
        let (modules, owner) = module_tree(root, &files, &src_dir);
        let root_names = RootNames::of(root, &modules);

        let mut ordered: Vec<(&String, &&SourceFile)> = files.iter().collect();
        ordered.sort_by_key(|(path, _)| path.as_str());
        let mut unreached = Vec::new();
        let mut scanned = 0;
        let mut edges: BTreeMap<(String, String), Site> = BTreeMap::new();
        for (path, file) in ordered {
            if *path == crate_root || file.is_test_file() {
                continue;
            }
            let Some(from) = owner.get(path) else {
                unreached.push(file.path.clone());
                continue;
            };
            scanned += 1;
            for Mention { line, head } in mentions(file, from.depth) {
                let Some(named) = root_names.module_named_by(&head, &modules) else {
                    continue;
                };
                if named != from.module {
                    let edge = (from.module.clone(), named.to_string());
                    edges.entry(edge).or_insert_with(|| Site {
                        file: file.path.clone(),
                        line,
                    });
                }
            }
        }
        Some(Self {
            modules,
            unreached,
            globbed: root_names.globbed,
            scanned,
            edges,
        })
    }

    /// Every edge, ordered by the module that names and then the one named.
    pub(in crate::passes) fn edges(&self) -> impl Iterator<Item = Edge<'_>> {
        self.edges
            .iter()
            .map(|((from, to), site)| Edge { from, to, site })
    }

    /// Every pair of modules that name each other, as `(a, b)` with `a < b`, and
    /// the place `a` first names `b`.
    pub(in crate::passes) fn mutual_pairs(&self) -> BTreeMap<(String, String), Site> {
        self.edges
            .iter()
            .filter(|((a, b), _)| a < b && self.edges.contains_key(&(b.clone(), a.clone())))
            .map(|(pair, site)| (pair.clone(), site.clone()))
            .collect()
    }
}

/// The repository-relative path with `/` separators on every platform.
fn normalized(file: &SourceFile) -> String {
    file.path.to_string_lossy().replace('\\', "/")
}

/// Resolve `rel` against `dir`, folding `.` and `..`.
fn join(dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').collect();
    for segment in rel.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// The file a `mod name;` is written in: where it is, and where the children it
/// declares are looked for.
struct DeclaringFile<'a> {
    dir: &'a str,
    stem: &'a str,
    layout: ChildLayout,
}

/// The files the module tree has claimed so far, and the claims whose own
/// declarations are still to be read.
struct Claims<'a> {
    files: &'a HashMap<String, &'a SourceFile>,
    owner: HashMap<String, Owner>,
    pending: VecDeque<(String, ChildLayout)>,
}

impl Claims<'_> {
    /// Give `path` to `owner` unless another claim already holds it. A
    /// candidate the corpus does not have is not an error: a child is one of two
    /// spellings (a file named after it, or a folder of that name holding its
    /// `mod.rs`) and only one of them exists.
    fn claim(&mut self, path: String, owner: &Owner, layout: ChildLayout) {
        if !self.files.contains_key(&path) || self.owner.contains_key(&path) {
            return;
        }
        self.owner.insert(path.clone(), owner.clone());
        self.pending.push_back((path, layout));
    }

    /// Claim, for `owner`, the files a `mod name;` declaration can name.
    ///
    /// Each enclosing inline block is one more folder, as rustc reads it: a
    /// `mod y;` inside `mod x { … }` is looked for under `x/`. A `#[path]`
    /// outside any inline block is relative to the declaring file's own folder;
    /// inside one, to that same nested folder.
    fn claim_declared(&mut self, from: &DeclaringFile<'_>, decl: &Declared, owner: &Owner) {
        let children = match from.layout {
            ChildLayout::Beside => from.dir.to_string(),
            ChildLayout::InFolder => format!("{}/{}", from.dir, from.stem),
        };
        let base = decl
            .inline
            .iter()
            .fold(children, |dir, block| format!("{dir}/{block}"));
        match &decl.path {
            Some(path) if decl.inline.is_empty() => {
                self.claim(join(from.dir, path), owner, ChildLayout::Beside);
            }
            Some(path) => self.claim(join(&base, path), owner, ChildLayout::Beside),
            None => {
                let name = &decl.name;
                self.claim(format!("{base}/{name}.rs"), owner, ChildLayout::InFolder);
                self.claim(format!("{base}/{name}/mod.rs"), owner, ChildLayout::Beside);
            }
        }
    }
}

/// The module names `lib.rs` declares and the owner of each reachable file.
/// Ownership is decided at the crate root alone: every file below a
/// declaration belongs to the top-level module the declaration sits in — the
/// outermost inline block around it, or the declaration itself — one level
/// deeper than the file that declared it, plus one per enclosing inline block.
fn module_tree(
    root: &SourceFile,
    files: &HashMap<String, &SourceFile>,
    src_dir: &str,
) -> (BTreeSet<String>, HashMap<String, Owner>) {
    let mut claims = Claims {
        files,
        owner: HashMap::new(),
        pending: VecDeque::new(),
    };
    let mut modules = BTreeSet::new();
    let crate_root = DeclaringFile {
        dir: src_dir,
        stem: "lib",
        layout: ChildLayout::Beside,
    };
    for decl in declarations(root) {
        let top = decl.inline.first().unwrap_or(&decl.name).clone();
        modules.insert(top.clone());
        let owner = Owner {
            module: top,
            depth: decl.steps_below_file(),
        };
        claims.claim_declared(&crate_root, &decl, &owner);
    }
    while let Some((path, layout)) = claims.pending.pop_front() {
        let (Some(file), Some((dir, leaf)), Some(parent)) = (
            files.get(&path),
            path.rsplit_once('/'),
            claims.owner.get(&path).cloned(),
        ) else {
            continue;
        };
        let declaring = DeclaringFile {
            dir,
            stem: leaf.trim_end_matches(".rs"),
            layout,
        };
        for decl in declarations(file) {
            let child = Owner {
                module: parent.module.clone(),
                depth: parent.depth.saturating_add(decl.steps_below_file()),
            };
            claims.claim_declared(&declaring, &decl, &child);
        }
    }
    (modules, claims.owner)
}

/// Every `mod name;` a file declares outside test code, with its `#[path]` and
/// the inline blocks around it.
fn declarations(file: &SourceFile) -> Vec<Declared> {
    let mut found = ModDeclarations {
        out: Vec::new(),
        inline: Vec::new(),
    };
    visit::visit_file(&mut found, &file.ast);
    found.out
}

struct ModDeclarations {
    out: Vec<Declared>,
    /// The inline `mod x { … }` blocks the walk is inside, outermost first.
    inline: Vec<String>,
}

impl<'ast> Visit<'ast> for ModDeclarations {
    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        if is_test_gated(&module.attrs) {
            return;
        }
        if module.content.is_some() {
            self.inline.push(module.ident.to_string());
            visit::visit_item_mod(self, module);
            self.inline.pop();
            return;
        }
        self.out.push(Declared {
            name: module.ident.to_string(),
            path: path_attribute(&module.attrs),
            // A snapshot: the walk pops this chain once the block is left.
            inline: self.inline.clone(),
        });
    }
}

/// The string a `#[path = "…"]` attribute carries.
fn path_attribute(attrs: &[syn::Attribute]) -> Option<String> {
    attrs.iter().find_map(|attr| {
        if !attr.path().is_ident("path") {
            return None;
        }
        let syn::Meta::NameValue(pair) = &attr.meta else {
            return None;
        };
        let syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(path),
            ..
        }) = &pair.value
        else {
            return None;
        };
        Some(path.value())
    })
}
