//! Workspace resolution — the crate dependency graph behind a build.
//!
//! A build starts at one root `axle.toml` (a `bin`) and reaches every
//! crate it transitively depends on through `[dependencies]` path edges,
//! plus any `[workspace] members` the root lists. This module loads each
//! crate's manifest once, records the `(alias, target)` edges that a
//! `use <alias>::…` resolves against, rejects dependency cycles, and
//! emits the crates in dependency-first (topological) order.
//!
//! The order **is** the [`CrateId`] assignment: a crate's id is its
//! position in the returned list, so dependencies always carry a smaller
//! id than their dependents and the root crate's id is stable. Sema
//! reuses these ids verbatim when it stamps `HirFunction::crate_id`, so
//! the project graph and the HIR never disagree on crate identity.
//!
//! Entry/exit: pure over the filesystem (reads `axle.toml` files);
//! failures surface as [`WorkspaceError`] data, never printed here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use axle_hir::CrateId;

use crate::graph::canon;
use crate::manifest::{CrateKind, Dependency, Manifest};

/// A failure while assembling the crate graph, returned as data so the
/// caller renders it.
#[derive(Debug)]
pub enum WorkspaceError {
    /// An `axle.toml` could not be read or parsed.
    Manifest { dir: PathBuf, msg: String },
    /// A declared dependency points at a directory with no `axle.toml`.
    MissingDependency {
        /// The crate that declared the dependency.
        from: PathBuf,
        /// The dependency name (its `[dependencies]` key).
        name: String,
        /// Where the dependency was expected to live.
        dir: PathBuf,
    },
    /// The dependency edges form a cycle. `path` is the crate-name chain
    /// that closes the loop (first repeats last).
    Cycle { path: Vec<String> },
    /// The crate dependency chain exceeded [`MAX_DEP_GRAPH_DEPTH`]. Cycles
    /// are already caught by the colour walk, so this only fires on a
    /// pathologically deep *acyclic* chain — a guard against a
    /// stack-overflow DoS on a generated workspace.
    DepGraphTooDeep { name: String, depth: usize },
}

/// Hard cap on crate-dependency recursion depth — the workspace analogue of
/// `graph::MAX_IMPORT_DEPTH`. Far past any real workspace; exceeding it
/// surfaces `WorkspaceError::DepGraphTooDeep` instead of overflowing.
const MAX_DEP_GRAPH_DEPTH: usize = 512;

/// One crate in the resolved graph.
#[derive(Debug, Clone)]
pub struct CrateNode {
    /// Topological id — dependencies have a smaller id than dependents.
    pub id: CrateId,
    /// The crate's package name (`[package] name`). Used as the stable
    /// identity for cross-crate symbol mangling.
    pub name: String,
    /// Directory holding the crate's `axle.toml`.
    pub manifest_dir: PathBuf,
    /// The crate's `src/` directory — the root `crate::…` resolves from.
    pub root: PathBuf,
    /// The crate's entry source file.
    pub entry: PathBuf,
    /// Whether the crate builds to a binary or a library.
    pub kind: CrateKind,
    /// This crate's direct dependencies as `(alias, target)`. The alias
    /// is the `[dependencies]` key a `use <alias>::…` names; the target
    /// is the dependency's [`CrateId`].
    pub deps: Vec<(String, CrateId)>,
    /// Native libraries this crate links (`[link] libs`).
    pub libs: Vec<String>,
    /// Native library search paths this crate adds (`[link] paths`).
    pub lib_paths: Vec<String>,
}

/// A resolved workspace: every crate in the build, dependency-first.
#[derive(Debug, Clone)]
pub struct Workspace {
    /// Crates in topological order (dependencies precede dependents).
    pub crates: Vec<CrateNode>,
    /// The build's entry crate (the root `bin`).
    pub root: CrateId,
}

/// Intermediate node addressed by a raw insertion index (before the
/// topological [`CrateId`] is assigned).
struct RawNode {
    name: String,
    manifest_dir: PathBuf,
    root: PathBuf,
    entry: PathBuf,
    kind: CrateKind,
    /// `(alias, raw-index)` edges to direct dependencies.
    deps: Vec<(String, usize)>,
    libs: Vec<String>,
    lib_paths: Vec<String>,
}

/// Load the crate dependency graph rooted at `root_dir` (the directory
/// holding the entry crate's `axle.toml`).
///
/// Follows `[dependencies]` path edges transitively and includes any
/// `[workspace] members`, loading each crate's manifest once. Returns the
/// crates in dependency-first order with their [`CrateId`]s assigned.
///
/// # Errors
/// [`WorkspaceError`] when a manifest is unreadable, a dependency
/// directory has no manifest, or the dependency edges form a cycle.
pub fn load_workspace(root_dir: &Path) -> Result<Workspace, WorkspaceError> {
    let mut builder = Builder::default();
    let root_raw = builder.load(root_dir)?;

    // Members are extra graph roots — compiled even if the root bin does
    // not depend on them — mirroring a Cargo workspace.
    if let Some(ws) = builder.root_workspace_members.clone() {
        for member in ws {
            let dir = root_dir.join(member);
            builder.load(&dir)?;
        }
    }

    let order = builder.toposort(root_raw)?;
    builder.finish(order, root_raw)
}

#[derive(Default)]
struct Builder {
    nodes: Vec<RawNode>,
    /// Canonical manifest dir → raw index, so a crate reached by two
    /// paths is loaded once.
    seen: HashMap<PathBuf, usize>,
    /// `[workspace] members` declared by the very first manifest loaded
    /// (the root), captured so `load_workspace` can seed them as roots.
    root_workspace_members: Option<Vec<String>>,
}

impl Builder {
    /// Load the crate at `dir` and, recursively, its dependencies.
    /// Returns the crate's raw index. Memoised on the canonical dir.
    fn load(&mut self, dir: &Path) -> Result<usize, WorkspaceError> {
        let key = canon(dir);
        if let Some(&idx) = self.seen.get(&key) {
            return Ok(idx);
        }

        let manifest = Manifest::load(dir).map_err(|msg| WorkspaceError::Manifest {
            dir: dir.to_path_buf(),
            msg,
        })?;
        if self.nodes.is_empty() {
            self.root_workspace_members = manifest.workspace.as_ref().map(|w| w.members.clone());
        }

        let node = RawNode {
            name: manifest.package.name.clone(),
            manifest_dir: key.clone(),
            root: dir.join(crate::layout::SRC_DIR),
            entry: manifest.entry_path(dir),
            kind: manifest.crate_kind(dir),
            deps: Vec::new(),
            libs: manifest.link.libs.clone(),
            lib_paths: manifest.link.paths.clone(),
        };
        // Reserve the index before recursing so a dependency cycle finds
        // this crate already registered (memoised) rather than looping.
        let idx = self.nodes.len();
        self.nodes.push(node);
        self.seen.insert(key, idx);

        let mut edges = Vec::new();
        for (name, dep) in &manifest.dependencies {
            let Dependency::Path { path } = dep;
            let dep_dir = dir.join(path);
            if !dep_dir.join(crate::manifest::MANIFEST_FILE).is_file() {
                return Err(WorkspaceError::MissingDependency {
                    from: dir.to_path_buf(),
                    name: name.clone(),
                    dir: dep_dir,
                });
            }
            let child = self.load(&dep_dir)?;
            edges.push((name.clone(), child));
        }
        self.nodes[idx].deps = edges;
        Ok(idx)
    }

    /// Depth-first post-order from `root`, rejecting cycles. Returns raw
    /// indices in dependency-first order.
    fn toposort(&self, root: usize) -> Result<Vec<usize>, WorkspaceError> {
        let mut order = Vec::new();
        let mut color = vec![Color::White; self.nodes.len()];
        // Every node is a potential root (members may be disconnected
        // from the entry's dependency closure).
        for start in 0..self.nodes.len() {
            self.visit(start, &mut color, &mut order, 0)?;
        }
        // `root` is always reachable, so it is already in `order`; the
        // loop above simply guarantees disconnected members are too.
        let _ = root;
        Ok(order)
    }

    fn visit(
        &self,
        idx: usize,
        color: &mut [Color],
        order: &mut Vec<usize>,
        depth: usize,
    ) -> Result<(), WorkspaceError> {
        if depth > MAX_DEP_GRAPH_DEPTH {
            return Err(WorkspaceError::DepGraphTooDeep {
                name: self.nodes[idx].name.clone(),
                depth,
            });
        }
        match color[idx] {
            Color::Black => return Ok(()),
            Color::Gray => {
                return Err(WorkspaceError::Cycle {
                    path: vec![self.nodes[idx].name.clone()],
                })
            }
            Color::White => {}
        }
        color[idx] = Color::Gray;
        for (_, child) in &self.nodes[idx].deps {
            match self.visit(*child, color, order, depth + 1) {
                Ok(()) => {}
                Err(WorkspaceError::Cycle { mut path }) => {
                    // Unwind the cycle path back up to the crate that closed it.
                    path.push(self.nodes[idx].name.clone());
                    return Err(WorkspaceError::Cycle { path });
                }
                Err(other) => return Err(other),
            }
        }
        color[idx] = Color::Black;
        order.push(idx);
        Ok(())
    }

    /// Assign [`CrateId`]s by topological position and rewrite the raw
    /// dependency indices into final ids.
    fn finish(mut self, order: Vec<usize>, root_raw: usize) -> Result<Workspace, WorkspaceError> {
        // raw index → CrateId (position in `order`).
        let mut id_of = vec![CrateId::ROOT; self.nodes.len()];
        for (pos, &raw) in order.iter().enumerate() {
            id_of[raw] = CrateId::new(pos as u32);
        }

        let mut crates = Vec::with_capacity(order.len());
        for &raw in &order {
            let node = std::mem::replace(
                &mut self.nodes[raw],
                RawNode {
                    name: String::new(),
                    manifest_dir: PathBuf::new(),
                    root: PathBuf::new(),
                    entry: PathBuf::new(),
                    kind: CrateKind::Bin,
                    deps: Vec::new(),
                    libs: Vec::new(),
                    lib_paths: Vec::new(),
                },
            );
            let deps = node
                .deps
                .into_iter()
                .map(|(alias, child_raw)| (alias, id_of[child_raw]))
                .collect();
            crates.push(CrateNode {
                id: id_of[raw],
                name: node.name,
                manifest_dir: node.manifest_dir,
                root: node.root,
                entry: node.entry,
                kind: node.kind,
                deps,
                libs: node.libs,
                lib_paths: node.lib_paths,
            });
        }

        Ok(Workspace {
            root: id_of[root_raw],
            crates,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Color {
    White,
    Gray,
    Black,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process;

    /// Build a throwaway workspace tree under the OS temp dir; the caller
    /// removes its parent.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("axle_ws_{}_{}", process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch ws");
        dir
    }

    fn write_crate(root: &Path, name: &str, manifest: &str, entry_file: &str, src: &str) {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("axle.toml"), manifest).unwrap();
        fs::write(dir.join("src").join(entry_file), src).unwrap();
    }

    #[test]
    fn test_load_workspace_orders_dependency_before_dependent() {
        let ws = scratch("topo");
        write_crate(
            &ws,
            "mathx",
            "[package]\nname = \"mathx\"\nkind = \"lib\"\n",
            "lib.axle",
            "pub fn add(a : i32, b : i32) : i32 { return a + b; }\n",
        );
        write_crate(
            &ws,
            "app",
            "[package]\nname = \"app\"\n\n[dependencies]\nmathx = { path = \"../mathx\" }\n",
            "main.axle",
            "fn main() : i32 { return 0; }\n",
        );

        let resolved = load_workspace(&ws.join("app")).expect("workspace");
        let names: Vec<&str> = resolved.crates.iter().map(|c| c.name.as_str()).collect();
        // Dependency-first: mathx precedes app.
        assert_eq!(names, vec!["mathx", "app"]);
        let app = resolved.crates.iter().find(|c| c.name == "app").unwrap();
        assert_eq!(app.id, resolved.root);
        assert_eq!(app.deps.len(), 1);
        assert_eq!(app.deps[0].0, "mathx");
        assert_eq!(app.kind, CrateKind::Bin);
        let mathx = &resolved.crates[0];
        assert_eq!(mathx.kind, CrateKind::Lib);
        assert_eq!(app.deps[0].1, mathx.id);

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn test_load_workspace_rejects_dependency_cycle() {
        let ws = scratch("cycle");
        write_crate(
            &ws,
            "a",
            "[package]\nname = \"a\"\n\n[dependencies]\nb = { path = \"../b\" }\n",
            "main.axle",
            "fn main() : i32 { return 0; }\n",
        );
        write_crate(
            &ws,
            "b",
            "[package]\nname = \"b\"\nkind = \"lib\"\n\n[dependencies]\na = { path = \"../a\" }\n",
            "lib.axle",
            "pub fn x() : i32 { return 0; }\n",
        );

        let err = load_workspace(&ws.join("a")).expect_err("cycle must be rejected");
        assert!(matches!(err, WorkspaceError::Cycle { .. }));

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn test_load_workspace_missing_dependency_dir_errors() {
        let ws = scratch("missing");
        write_crate(
            &ws,
            "app",
            "[package]\nname = \"app\"\n\n[dependencies]\nghost = { path = \"../ghost\" }\n",
            "main.axle",
            "fn main() : i32 { return 0; }\n",
        );

        let err = load_workspace(&ws.join("app")).expect_err("missing dep must error");
        assert!(matches!(err, WorkspaceError::MissingDependency { .. }));

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn test_load_workspace_single_crate_has_one_node() {
        let ws = scratch("single");
        write_crate(
            &ws,
            "solo",
            "[package]\nname = \"solo\"\n",
            "main.axle",
            "fn main() : i32 { return 0; }\n",
        );

        let resolved = load_workspace(&ws.join("solo")).expect("workspace");
        assert_eq!(resolved.crates.len(), 1);
        assert_eq!(resolved.crates[0].id, resolved.root);
        assert_eq!(resolved.root, CrateId::ROOT);

        let _ = fs::remove_dir_all(&ws);
    }
}
