//! Building the graph: load each manifest once, reject a cycle, and
//! emit the crates dependency-first so a `CrateId` is a position.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::mem;
use std::path::{Path, PathBuf};

use axle_common::target::{self, TargetFacts};
use axle_hir_core::ids::CrateId;

use super::model::{CrateNode, Workspace, WorkspaceError, MAX_DEP_GRAPH_DEPTH};
use crate::graph::canon;
use crate::manifest::{CrateKind, Manifest};
use crate::ports::{fold_features, PortError, PortTable};
use crate::{layout, manifest};

/// The targets a manifest promises, as facts.
///
/// A triple that names no target this compiler has is refused here
/// rather than skipped: the promise is what the port checks enforce, and
/// a misspelt one would read as a promise kept.
fn triples_as_facts(
    triples: &[String],
    features: &BTreeSet<String>,
) -> Result<Vec<TargetFacts>, PortError> {
    triples
        .iter()
        .map(|triple| {
            TargetFacts::from_triple(triple)
                .map(|facts| facts.with_features(features.clone()))
                .ok_or_else(|| PortError::UnknownTarget {
                    target: triple.clone(),
                    valid: target::all_triples()
                        .into_iter()
                        .map(str::to_string)
                        .collect(),
                })
        })
        .collect()
}

/// How a crate enters the graph, which decides the root it is read from.
///
/// A build links one program, the root's. Every other crate — a workspace
/// member as much as a dependency — is a library to that program, so it is
/// read from its library root when it has one: its own `main.axle` is never
/// this build's program. Deciding by role rather than by the edge that
/// reached the crate first is what keeps the answer independent of the order
/// `[members]` lists the crates in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The crate the build is for: [`Manifest::own_root`].
    Root,
    /// Any other crate: [`Manifest::dependency_root`].
    Library,
}

/// Assemble the graph rooted at `dir`, with `enable` asked of the root.
pub(super) fn assemble(dir: &Path, enable: &[String]) -> Result<Workspace, WorkspaceError> {
    let mut builder = Builder::default();
    builder.request(dir, enable);
    let root_raw = builder.load(dir, Reach::Root)?;

    // Members are extra graph roots, compiled even when the root does not
    // depend on them — as libraries: the build's one program is the root's.
    for member in builder.root_workspace_members.clone().unwrap_or_default() {
        builder.load(&dir.join(member), Reach::Library)?;
    }

    let order = builder.toposort(root_raw)?;
    builder.finish(order, root_raw)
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
    ports: PortTable,
    /// `[features]` as the manifest declares them, name → default state.
    declared: BTreeMap<String, bool>,
    /// `[package] targets`, still as triples: they become facts once the
    /// features they are folded with are settled.
    promised: Vec<String>,
    targets: Vec<TargetFacts>,
    features: BTreeSet<String>,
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
    /// Canonical manifest dir → every feature anybody asked that crate to
    /// enable: the `--features` flag for the root, a `[dependencies]`
    /// edge's `features` for the rest.
    ///
    /// A union, and sound as one because a request only ever *enables*:
    /// two dependents asking for different features both get theirs,
    /// whichever order the walk reached them in, and neither takes
    /// anything away from the other.
    requested: HashMap<PathBuf, BTreeSet<String>>,
}

impl Builder {
    /// Note that somebody wants `names` enabled in the crate at `dir`.
    ///
    /// Recorded against the directory rather than the node, because it
    /// may arrive before the node exists or after it was built for
    /// another dependent — which is why the fold happens in `finish`.
    fn request(&mut self, dir: &Path, names: &[String]) {
        if names.is_empty() {
            return;
        }
        self.requested
            .entry(canon(dir))
            .or_default()
            .extend(names.iter().cloned());
    }

    /// Load the crate at `dir` and, recursively, its dependencies.
    /// Returns the crate's raw index. Memoised on the canonical dir: the root
    /// is loaded first and every other crate as a library, so a directory is
    /// read one way whichever path reaches it. A crate that depends on the
    /// root gets the root as it was loaded, from its own root.
    fn load(&mut self, dir: &Path, reach: Reach) -> Result<usize, WorkspaceError> {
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

        let crate_root = match reach {
            Reach::Root => manifest.own_root(dir),
            Reach::Library => manifest.dependency_root(dir),
        };
        let node = RawNode {
            name: manifest.package.name.clone(),
            manifest_dir: key.clone(),
            root: dir.join(layout::SRC_DIR),
            entry: crate_root.entry,
            kind: crate_root.kind,
            deps: Vec::new(),
            libs: manifest.link.libs.clone(),
            lib_paths: manifest.link.paths.clone(),
            // R1 runs here, at the one place a manifest becomes a node:
            // a `when` naming a value no axis has, or a feature nobody
            // declared, is a port that could never be active.
            ports: PortTable::from_manifest(&manifest).map_err(|error| {
                WorkspaceError::PortTable {
                    dir: dir.to_path_buf(),
                    error: Box::new(error),
                }
            })?,
            // The features and the promises they are tested against are
            // settled after the walk, not here: a crate two dependents
            // reach is loaded once, and the second edge's request arrives
            // after this point.
            declared: manifest.features.clone(),
            promised: manifest.package.targets.clone(),
            targets: Vec::new(),
            features: BTreeSet::new(),
        };
        // Reserve the index before recursing so a dependency cycle finds
        // this crate already registered (memoised) rather than looping.
        let idx = self.nodes.len();
        self.nodes.push(node);
        self.seen.insert(key, idx);

        let mut edges = Vec::new();
        for (name, dep) in &manifest.dependencies {
            let dep_dir = dir.join(dep.path());
            if !dep_dir.join(manifest::MANIFEST_FILE).is_file() {
                return Err(WorkspaceError::MissingDependency {
                    from: dir.to_path_buf(),
                    name: name.clone(),
                    dir: dep_dir,
                });
            }
            // Recorded before the recursion and read after the whole walk
            // — a crate reached by two dependents is loaded once, and the
            // second edge's request would otherwise arrive after its node
            // was already built.
            self.request(&dep_dir, dep.features());
            let child = self.load(&dep_dir, Reach::Library)?;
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
        self.settle_features()?;

        let mut crates = Vec::with_capacity(order.len());
        for &raw in &order {
            let node = mem::replace(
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
                    ports: PortTable::default(),
                    declared: BTreeMap::new(),
                    promised: Vec::new(),
                    targets: Vec::new(),
                    features: BTreeSet::new(),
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
                ports: node.ports,
                targets: node.targets,
                features: node.features,
            });
        }

        Ok(Workspace {
            root: id_of[root_raw],
            crates,
        })
    }

    /// Fold every request into the crate it was addressed to, and turn
    /// the promises into facts against the result.
    ///
    /// After the whole walk, because a crate two dependents reach is
    /// loaded once and the second edge's request arrives when its node
    /// already exists. Doing it per node at load time would give that
    /// crate whichever set the *first* dependent asked for, which is an
    /// answer that depends on the order the graph happened to be walked.
    fn settle_features(&mut self) -> Result<(), WorkspaceError> {
        for node in &mut self.nodes {
            let asked = self.requested.get(&node.manifest_dir);
            let overrides: BTreeMap<String, bool> = asked
                .into_iter()
                .flatten()
                .map(|name| (name.clone(), true))
                .collect();
            node.features = fold_features(&node.declared, &overrides);
            node.targets = triples_as_facts(&node.promised, &node.features).map_err(|error| {
                WorkspaceError::PortTable {
                    dir: node.manifest_dir.clone(),
                    error: Box::new(error),
                }
            })?;
        }
        Ok(())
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
    use std::{env, fs, process};

    use super::*;
    use crate::workspace::{load_workspace, load_workspace_with_features};

    /// Build a throwaway workspace tree under the OS temp dir; the caller
    /// removes its parent.
    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("axle_ws_{}_{}", process::id(), tag));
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

    /// A crate with both roots is a library to its dependents and a program
    /// to its own build: rooted at `main.axle`, a dependent would see only
    /// what the program calls, and lose every item written for it to test.
    #[test]
    fn test_load_workspace_roots_a_dependency_at_its_library() {
        let ws = scratch("dual");
        write_crate(
            &ws,
            "codec",
            "[package]\nname = \"codec\"\n",
            "main.axle",
            "fn main() : i32 { return 0; }\n",
        );
        fs::write(
            ws.join("codec").join("src").join("lib.axle"),
            "pub fn oracle() : i32 { return 1; }\n",
        )
        .unwrap();
        write_crate(
            &ws,
            "check",
            "[package]\nname = \"check\"\n\n[dependencies]\ncodec = { path = \"../codec\" }\n",
            "main.axle",
            "fn main() : i32 { return 0; }\n",
        );

        let resolved = load_workspace(&ws.join("check")).expect("workspace");
        let codec = resolved.crates.iter().find(|c| c.name == "codec").unwrap();
        assert_eq!(codec.kind, CrateKind::Lib);
        assert!(codec.entry.ends_with("lib.axle"), "{:?}", codec.entry);

        let alone = load_workspace(&ws.join("codec")).expect("workspace");
        let program = alone.crates.iter().find(|c| c.name == "codec").unwrap();
        assert_eq!(program.kind, CrateKind::Bin);
        assert!(program.entry.ends_with("main.axle"), "{:?}", program.entry);

        let _ = fs::remove_dir_all(&ws);
    }

    /// A member that is also a dependency is read from its library root in
    /// every order `[members]` lists it: the program is the root's, and the
    /// dependent needs the items `main.axle` never calls.
    #[test]
    fn test_load_workspace_reads_a_member_at_its_library_in_any_order() {
        for (tag, members) in [
            ("member_first", r#""codec", "check""#),
            ("dependent_first", r#""check", "codec""#),
        ] {
            let ws = scratch(tag);
            fs::create_dir_all(ws.join("src")).unwrap();
            let root = format!("[package]\nname = \"app\"\n\n[workspace]\nmembers = [{members}]\n");
            fs::write(ws.join("axle.toml"), root).unwrap();
            fs::write(
                ws.join("src").join("main.axle"),
                "fn main() : i32 { return 0; }\n",
            )
            .unwrap();
            write_crate(
                &ws,
                "codec",
                "[package]\nname = \"codec\"\n",
                "main.axle",
                "fn main() : i32 { return 0; }\n",
            );
            fs::write(
                ws.join("codec").join("src").join("lib.axle"),
                "pub fn oracle() : i32 { return 1; }\n",
            )
            .unwrap();
            write_crate(
                &ws,
                "check",
                "[package]\nname = \"check\"\n\n[dependencies]\ncodec = { path = \"../codec\" }\n",
                "main.axle",
                "fn main() : i32 { return 0; }\n",
            );

            let resolved = load_workspace(&ws).expect("workspace");
            let codec = resolved.crates.iter().find(|c| c.name == "codec").unwrap();
            assert_eq!(codec.kind, CrateKind::Lib, "{tag}");
            assert!(
                codec.entry.ends_with("lib.axle"),
                "{tag}: {:?}",
                codec.entry
            );

            let _ = fs::remove_dir_all(&ws);
        }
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

    /// A dependency's features come from the edge that names it, and a
    /// crate two dependents reach gets the union of what both asked.
    ///
    /// Both halves matter and only the second is subtle: the second
    /// edge's request arrives when the dependency's node already exists,
    /// so a fold done at load time would hand it whichever set the walk
    /// happened to reach first.
    #[test]
    fn test_dependency_edge_enables_a_feature_and_two_edges_union() {
        let ws = scratch("features");
        write_crate(
            &ws,
            "backend",
            "[package]\nname = \"backend\"\nkind = \"lib\"\n\
             [features]\nalpha = false\nbeta = false\n",
            "lib.axle",
            "pub fn v() : i32 { return 1; }\n",
        );
        write_crate(
            &ws,
            "one",
            "[package]\nname = \"one\"\nkind = \"lib\"\n\
             [dependencies]\nbackend = { path = \"../backend\", features = [\"alpha\"] }\n",
            "lib.axle",
            "pub fn a() : i32 { return 1; }\n",
        );
        write_crate(
            &ws,
            "app",
            "[package]\nname = \"app\"\n\
             [dependencies]\n\
             one = { path = \"../one\" }\n\
             backend = { path = \"../backend\", features = [\"beta\"] }\n",
            "main.axle",
            "fn main() : i32 { return 0; }\n",
        );

        let resolved = load_workspace(&ws.join("app")).expect("workspace loads");
        let backend = resolved
            .crates
            .iter()
            .find(|c| c.name == "backend")
            .expect("the dependency is in the graph");
        assert!(
            backend.features.contains("alpha") && backend.features.contains("beta"),
            "both edges' requests must survive, got {:?}",
            backend.features
        );

        // The dependent itself declared neither, so nothing leaked upward.
        let app = resolved
            .crates
            .iter()
            .find(|c| c.name == "app")
            .expect("the root is in the graph");
        assert!(
            app.features.is_empty(),
            "a request is addressed to the crate that declares the feature, got {:?}",
            app.features
        );

        let _ = fs::remove_dir_all(&ws);
    }

    /// `--features` reaches the root crate and stops there.
    ///
    /// Not a nicety: two crates may each declare a feature of the same
    /// name meaning different things, and a flag that enabled both would
    /// be turning on something nobody asked for.
    #[test]
    fn test_root_features_flag_does_not_reach_a_dependency() {
        let ws = scratch("rootflag");
        write_crate(
            &ws,
            "backend",
            "[package]\nname = \"backend\"\nkind = \"lib\"\n[features]\nalpha = false\n",
            "lib.axle",
            "pub fn v() : i32 { return 1; }\n",
        );
        write_crate(
            &ws,
            "app",
            "[package]\nname = \"app\"\n[features]\nalpha = false\n\
             [dependencies]\nbackend = { path = \"../backend\" }\n",
            "main.axle",
            "fn main() : i32 { return 0; }\n",
        );

        let enable = vec!["alpha".to_string()];
        let resolved =
            load_workspace_with_features(&ws.join("app"), &enable).expect("workspace loads");
        let app = resolved
            .crates
            .iter()
            .find(|c| c.name == "app")
            .expect("the root crate is always in the graph");
        let backend = resolved
            .crates
            .iter()
            .find(|c| c.name == "backend")
            .expect("the dependency the root declares is in the graph");
        assert!(app.features.contains("alpha"), "the root gets the flag");
        assert!(
            backend.features.is_empty(),
            "the dependency declares its own `alpha` and was not asked, got {:?}",
            backend.features
        );

        let _ = fs::remove_dir_all(&ws);
    }
}
