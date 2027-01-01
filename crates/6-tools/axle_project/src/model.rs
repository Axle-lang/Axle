//! Project model for the LSP — discover a project from any file, then
//! enumerate its compilation unit's files without merging them.
//!
//! Unlike [`merge`](crate::merge) (which concatenates for the CLI), this
//! returns the *list* of files so the LSP can lex/parse each with its own
//! [`SourceId`](axle_diagnostics::SourceId) and keep per-file spans for
//! cross-file navigation. The crate root used for `crate::` resolution is
//! the directory holding the entry file (the package `src/`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use axle_common::target::TargetFacts;

use crate::graph::{canon, collect_axle_files, parse_file, visit, FileInfo, ReadFn, ResolveError};
use crate::manifest::{FmtSection, Manifest};
use crate::ports::{self, ActivePorts, PortTable};
use crate::{layout, manifest};

/// A discovered project: where `crate::` resolves from, the manifest
/// entry, and its path dependencies. Cheap to clone.
#[derive(Debug, Clone)]
pub struct ProjectModel {
    /// Crate root — the directory `crate::…` resolves against (the
    /// package `src/`, or the entry file's own directory when loose).
    pub root: PathBuf,
    /// The entry source file (`src/main.axle` by default).
    pub entry: PathBuf,
    /// Path dependencies from the manifest, each with its own ports.
    pub deps: Vec<Dep>,
    /// Formatter overrides from the manifest's `[fmt]` table. Default
    /// (all-absent) when there is no manifest. The drivers convert this to
    /// an `axle_fmt::FmtConfig`.
    pub fmt: FmtSection,
    /// The crate's ports, with the host's one already chosen. An editor
    /// analyses the build this machine makes, so the selection is the
    /// host's and never a `--target`'s.
    pub ports: ActivePorts,
}

/// One path dependency: the name a `use` spells, its source root, and
/// **its own** ports.
///
/// The ports travel with the dependency because they are declared in its
/// manifest and nowhere else: a platform library names every backend it
/// has, and the program that uses it names none. Resolving a dependency
/// with the dependent's table would put every port's files in one
/// namespace, which is the same class declared twice.
#[derive(Debug, Clone)]
pub struct Dep {
    /// The crate name a `use <name>::…` spells.
    pub name: String,
    /// Its package source root — where `crate::` resolves from inside it.
    pub root: PathBuf,
    /// Its ports, with the host's one chosen.
    pub ports: ActivePorts,
}

/// Discover the project that owns `file`. Walks ancestors for an
/// `axle.toml`; on a hit the manifest dictates entry + deps and the crate
/// root is the entry's directory. With no manifest it falls back to the
/// nearest ancestor `src/` (entry = its `main.axle` when present) or, last
/// resort, the file's own directory with the file itself as entry — so a
/// loose folder still gets sibling-import resolution.
pub fn discover(file: &Path) -> ProjectModel {
    let start = canon(file);
    if let Some(model) = discover_manifest(&start) {
        return model;
    }
    fallback(&start)
}

/// The nearest `axle.toml` above a file, when it cannot be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFault {
    /// The manifest file that was refused.
    pub manifest: PathBuf,
    /// Why the manifest was refused, as the loader words it.
    pub message: String,
}

/// The fault of the nearest manifest above `file`, or `None` when there is no
/// manifest or it loads.
///
/// [`discover`] degrades a malformed manifest to defaults so analysis keeps
/// working; a tool that rewrites files under those defaults (the formatter)
/// asks this first and refuses instead.
pub fn manifest_fault(file: &Path) -> Option<ManifestFault> {
    let manifest = manifest_above(file)?;
    let message = Manifest::load(manifest.parent()?).err()?;
    Some(ManifestFault { manifest, message })
}

/// The nearest `axle.toml` above `file`, which is the one that owns it.
pub fn manifest_above(file: &Path) -> Option<PathBuf> {
    canon(file)
        .ancestors()
        .skip(1)
        .map(|folder| folder.join(manifest::MANIFEST_FILE))
        .find(|manifest| manifest.is_file())
}

/// The port a manifest's crate resolves through for `facts`.
///
/// A table the compiler would refuse degrades to "no ports" rather than
/// blanking the project: the real diagnostic belongs to the build, which
/// reads the same manifest and reports it against the `axle.toml` line
/// that is wrong. An IDE that resolved nothing instead would redden every
/// file in the crate to say one thing.
///
/// The crate's own `[features]` defaults are folded in here, because a
/// feature is declared in the manifest being read and nowhere else.
fn ports_of(
    manifest: &Manifest,
    facts: &TargetFacts,
    requested: &BTreeMap<String, bool>,
) -> ActivePorts {
    resolved_ports_of(manifest, facts, requested).unwrap_or_default()
}

/// The port selection of `manifest`, or `None` when its table is one the
/// compiler would refuse.
fn resolved_ports_of(
    manifest: &Manifest,
    facts: &TargetFacts,
    requested: &BTreeMap<String, bool>,
) -> Option<ActivePorts> {
    let facts = facts
        .clone()
        .with_features(ports::fold_features(&manifest.features, requested));
    PortTable::from_manifest(manifest)
        .ok()
        .and_then(|table| ActivePorts::select(table, &facts).ok())
}

/// The same, for this machine — what an editor analyses, since it
/// analyses the build this machine makes and never a `--target`'s.
fn host_ports(manifest: &Manifest) -> ActivePorts {
    ports_of(manifest, &TargetFacts::host(), &BTreeMap::new())
}

/// The crate root and active ports a **single-file** compilation resolves
/// against.
///
/// `axle build <file>` exists beside `axle build <dir>`, and a file
/// inside a project is part of that project even when it is named
/// directly: its `crate::` paths root at the package's source directory,
/// and the ones that reach a seam resolve through the port this build
/// compiles. Reading the manifest here is what keeps the two entry points
/// answering the same question — without it the same file builds through
/// its project and fails through its own path, with the missing backend
/// surfacing as an unknown type far from its cause, which is the failure
/// ports exist to prevent.
///
/// A file with no manifest above it — a sample, a scratch file — roots at
/// its own directory with no ports.
pub fn file_context(file: &Path, facts: &TargetFacts) -> (PathBuf, ActivePorts) {
    file_context_with_features(file, facts, &[])
}

/// The same, with `enable` turned on in the manifest that owns the file.
///
/// What `--features` hands a single-file build: the file belongs to its
/// project's root crate, so the request reaches it the way it reaches the
/// root of a directory build. A name the manifest does not declare enables
/// nothing.
pub fn file_context_with_features(
    file: &Path,
    facts: &TargetFacts,
    enable: &[String],
) -> (PathBuf, ActivePorts) {
    let requested: BTreeMap<String, bool> =
        enable.iter().map(|name| (name.clone(), true)).collect();
    let start = canon(file);
    let mut dir = start.parent();
    while let Some(d) = dir {
        if d.join(manifest::MANIFEST_FILE).is_file() {
            // The nearest manifest owns the file even when malformed: a
            // table nobody can read carries no ports, and the root falls
            // back to the package layout's `src/`.
            let Ok(manifest) = Manifest::load(d) else {
                return (canon(&d.join(layout::SRC_DIR)), ActivePorts::default());
            };
            let root = canon(&manifest.entry_path(d))
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| d.to_path_buf());
            return (root, ports_of(&manifest, facts, &requested));
        }
        dir = d.parent();
    }
    let own_dir = start
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    (own_dir, ActivePorts::default())
}

/// The same, for a dependency named by its **source root** — its
/// manifest sits one directory above.
///
/// A dependency is enumerated rather than walked, so "no ports" would not
/// degrade gracefully here: every backend it declares would land in one
/// namespace. A table that cannot be resolved therefore excludes all of its
/// port directories instead.
fn host_ports_of(src_root: &Path) -> ActivePorts {
    let Some(manifest) = src_root.parent().and_then(|dir| Manifest::load(dir).ok()) else {
        return ActivePorts::default();
    };
    resolved_ports_of(&manifest, &TargetFacts::host(), &BTreeMap::new())
        .unwrap_or_else(|| ActivePorts::excluding_every_port(&manifest))
}

/// Try to find and load an `axle.toml` in an ancestor directory.
fn discover_manifest(file: &Path) -> Option<ProjectModel> {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d.join(manifest::MANIFEST_FILE).is_file() {
            // The nearest manifest owns the file even when malformed —
            // degrade to a no-deps model on its package layout instead of
            // re-rooting at some other ancestor (the CLI surfaces the
            // manifest error for this same directory).
            let Ok(manifest) = Manifest::load(d) else {
                let src = d.join(layout::SRC_DIR);
                // No manifest to read the crate kind from — pick the entry
                // by presence so a lib (only `src/lib.axle`, no `main.axle`)
                // with a malformed manifest still resolves its import
                // closure instead of pointing at a non-existent `main.axle`.
                let entry_file = if !src.join(layout::ENTRY_FILE).is_file()
                    && src.join(layout::LIB_ENTRY_FILE).is_file()
                {
                    layout::LIB_ENTRY_FILE
                } else {
                    layout::ENTRY_FILE
                };
                return Some(ProjectModel {
                    entry: canon(&src.join(entry_file)),
                    root: canon(&src),
                    deps: Vec::new(),
                    fmt: FmtSection::default(),
                    ports: ActivePorts::default(),
                });
            };
            let entry = canon(&manifest.entry_path(d));
            let root = entry
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| d.to_path_buf());
            let deps = manifest
                .dependency_roots(d)
                .into_iter()
                .map(|(name, root)| Dep {
                    ports: host_ports_of(&root),
                    name,
                    root,
                })
                .collect();
            let fmt = manifest.fmt.clone();
            let ports = host_ports(&manifest);
            return Some(ProjectModel {
                root,
                entry,
                deps,
                fmt,
                ports,
            });
        }
        dir = d.parent();
    }
    None
}

/// No manifest: use the nearest ancestor `src/` as the crate root, else
/// the file's own directory. `crate::` then resolves from there.
fn fallback(file: &Path) -> ProjectModel {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d.file_name().map(|n| n == layout::SRC_DIR).unwrap_or(false) {
            let main = d.join(layout::ENTRY_FILE);
            let entry = if main.is_file() {
                canon(&main)
            } else {
                file.to_path_buf()
            };
            return ProjectModel {
                root: d.to_path_buf(),
                entry,
                deps: Vec::new(),
                fmt: FmtSection::default(),
                ports: ActivePorts::default(),
            };
        }
        dir = d.parent();
    }
    let root = file
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    ProjectModel {
        root,
        entry: file.to_path_buf(),
        deps: Vec::new(),
        fmt: FmtSection::default(),
        ports: ActivePorts::default(),
    }
}

/// The files of the project's compilation unit, dependency-first
/// (see [`build_unit`]).
pub fn file_set(
    model: &ProjectModel,
    extra_roots: &[PathBuf],
    read: &ReadFn<'_>,
) -> Result<Vec<PathBuf>, ResolveError> {
    build_unit(model, extra_roots, read).map(|(order, _)| order)
}

/// Walk the import graph from each dependency tree, then the entry, then
/// each `extra_root` (the LSP passes the active file so an as-yet-
/// unimported buffer still gets project context), returning the
/// dependency-first file order **and** the parsed [`FileInfo`] cache so a
/// caller (the LSP's span-preserving [`unit`](crate::unit::unit)) can reuse the
/// per-file use-sites without re-parsing. `read` lets the caller serve the
/// active file from an unsaved buffer.
pub(crate) fn build_unit(
    model: &ProjectModel,
    extra_roots: &[PathBuf],
    read: &ReadFn<'_>,
) -> Result<(Vec<PathBuf>, HashMap<PathBuf, FileInfo>), ResolveError> {
    let dep_names: HashSet<String> = model.deps.iter().map(|d| d.name.clone()).collect();
    let mut cache: HashMap<PathBuf, FileInfo> = HashMap::new();
    let mut order: Vec<PathBuf> = Vec::new();
    let mut done: HashSet<PathBuf> = HashSet::new();
    let mut on_stack: HashSet<PathBuf> = HashSet::new();

    for dep in &model.deps {
        // A dependency is enumerated, not walked from an entry, so the
        // files of a port this build does not compile have to be dropped
        // here — nothing downstream would tell them apart from the
        // active port's.
        let files: Vec<PathBuf> = collect_axle_files(&dep.root)
            .into_iter()
            .filter(|f| {
                f.file_name()
                    .map(|n| n != layout::ENTRY_FILE)
                    .unwrap_or(true)
            })
            .filter(|f| !dep.ports.excludes(f))
            .collect();
        for f in &files {
            parse_file(f, &dep.root, &mut cache, &dep_names, &dep.ports, read)?;
        }
        for f in &files {
            visit(f, &cache, &mut order, &mut done, &mut on_stack);
        }
    }

    if model.entry.is_file() {
        parse_file(
            &model.entry,
            &model.root,
            &mut cache,
            &dep_names,
            &model.ports,
            read,
        )?;
        visit(&model.entry, &cache, &mut order, &mut done, &mut on_stack);
    }

    // An `extra_root` is the editor's active buffer, parsed under the
    // crate's own ports whatever directory it sits in: a file of a port this
    // machine does not build is still worth analysing, and refusing it would
    // blank the editor on exactly the file being written.
    for extra in extra_roots {
        parse_file(
            extra,
            &model.root,
            &mut cache,
            &dep_names,
            &model.ports,
            read,
        )?;
        visit(extra, &cache, &mut order, &mut done, &mut on_stack);
    }

    Ok((order, cache))
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process};

    use super::*;
    use crate::graph;

    fn scratch_src(tag: &str) -> PathBuf {
        let dir = env::temp_dir()
            .join(format!("axle_model_{}_{}", process::id(), tag))
            .join("src");
        fs::create_dir_all(&dir).expect("create scratch src");
        dir
    }

    #[test]
    fn test_discover_falls_back_to_src_root() {
        let src = scratch_src("disc_src");
        fs::write(src.join("main.axle"), "fn main() : i32 { return 0; }\n").unwrap();
        let model = discover(&src.join("main.axle"));
        assert_eq!(canon(&model.root), canon(&src));
        assert!(model.deps.is_empty());
        let _ = fs::remove_dir_all(src.parent().unwrap());
    }

    #[test]
    fn test_file_set_collects_entry_and_imported_sibling() {
        let src = scratch_src("fs_unit");
        fs::create_dir_all(src.join("world")).unwrap();
        fs::write(
            src.join("world/thing.axle"),
            "fn val() : i32 { return 5; }\n",
        )
        .unwrap();
        fs::write(
            src.join("main.axle"),
            "use crate::world::thing::val;\nfn main() : i32 { return val(); }\n",
        )
        .unwrap();
        let model = discover(&src.join("main.axle"));
        let files = file_set(&model, &[], &graph::disk_read).expect("file set");
        let names: Vec<String> = files
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .collect();
        // Dependency-first: the sibling module precedes the entry.
        assert!(names.iter().any(|n| n == "thing.axle"));
        assert!(names.iter().any(|n| n == "main.axle"));
        let ti = names.iter().position(|n| n == "thing.axle").unwrap();
        let mi = names.iter().position(|n| n == "main.axle").unwrap();
        assert!(ti < mi, "dependency must precede entry");
        let _ = fs::remove_dir_all(src.parent().unwrap());
    }

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("axle_model_proj_{}_{}", process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch project");
        dir
    }

    #[test]
    fn test_discover_manifest_reads_entry_and_path_deps_exactly() {
        // `discover_manifest` resolves `root`/`entry` from the manifest's
        // own package layout and every `[dependencies]` path entry into
        // `(name, <dep>/src)` — a dropped or misnamed one silently drops
        // that crate's whole source tree from the build.
        let proj = scratch_dir("manifest_deps");
        fs::create_dir_all(proj.join("app/src")).unwrap();
        fs::write(
            proj.join("app/axle.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\nmathx = { path = \"../mathx\" }\n",
        )
        .unwrap();
        fs::write(
            proj.join("app/src/main.axle"),
            "fn main() : i32 { return 0; }\n",
        )
        .unwrap();
        fs::create_dir_all(proj.join("mathx/src")).unwrap();

        let model = discover(&proj.join("app/src/main.axle"));
        assert_eq!(model.root, canon(&proj.join("app/src")));
        assert_eq!(model.entry, canon(&proj.join("app/src/main.axle")));
        assert_eq!(model.deps.len(), 1);
        assert_eq!(model.deps[0].name, "mathx");
        // The dependency root `d.join(path)/src` is not `canon`icalised, so
        // its literal form is platform-dependent (a verbatim base folds the
        // `../mathx` segment, a plain base keeps it). Assert the resolved
        // identity instead: it must point at the sibling crate's `src`.
        assert_eq!(canon(&model.deps[0].root), canon(&proj.join("mathx/src")));
        assert!(
            model.fmt.max_line_width.is_none(),
            "no [fmt] table ⇒ all-default"
        );

        let _ = fs::remove_dir_all(&proj);
    }

    #[test]
    fn test_discover_manifest_malformed_degrades_to_package_layout_no_deps() {
        // A present-but-unparseable `axle.toml` must not re-root the
        // project at some unrelated ancestor: it degrades to the nearest
        // manifest's own package layout (`src/main.axle`, no deps) rather
        // than silently falling further back and losing the crate root.
        let proj = scratch_dir("manifest_malformed");
        fs::create_dir_all(proj.join("src")).unwrap();
        fs::write(proj.join("axle.toml"), "this is { not valid toml").unwrap();
        fs::write(
            proj.join("src/main.axle"),
            "fn main() : i32 { return 0; }\n",
        )
        .unwrap();

        let model = discover(&proj.join("src/main.axle"));
        assert_eq!(model.root, canon(&proj.join("src")));
        assert_eq!(model.entry, canon(&proj.join("src/main.axle")));
        assert!(
            model.deps.is_empty(),
            "a malformed manifest carries no deps"
        );

        let _ = fs::remove_dir_all(&proj);
    }

    /// The formatter trusts `manifest_fault` to speak for the manifest
    /// `discover` degraded; a nested broken manifest under a sound one is the
    /// shape on which two ancestor searches would part ways.
    #[test]
    fn test_manifest_fault_names_the_manifest_discover_degraded_on() {
        let proj = scratch_dir("fault_nested");
        fs::create_dir_all(proj.join("inner/src")).unwrap();
        fs::write(proj.join("axle.toml"), "[package]\nname = \"outer\"\n").unwrap();
        fs::write(proj.join("inner/axle.toml"), "this is { not valid toml").unwrap();
        let file = proj.join("inner/src/main.axle");
        fs::write(&file, "fn main() : i32 { return 0; }\n").unwrap();

        let fault = manifest_fault(&file).expect("the nearest manifest is malformed");
        let model = discover(&file);

        assert_eq!(fault.manifest.parent(), model.root.parent());
        assert_eq!(model.root, canon(&proj.join("inner/src")));

        let sound = proj.join("src");
        fs::create_dir_all(&sound).unwrap();
        fs::write(sound.join("main.axle"), "fn main() : i32 { return 0; }\n").unwrap();
        assert_eq!(manifest_fault(&sound.join("main.axle")), None);

        let _ = fs::remove_dir_all(&proj);
    }

    #[test]
    fn test_build_unit_diamond_import_dedups_shared_dependency() {
        // main imports `a` and `b`, both importing the shared sibling `c`.
        // The post-order walk's `done` set must dedup `c` — a regression
        // would either duplicate its declarations (redefinition) or order
        // it after a dependent.
        let src = scratch_src("diamond");
        fs::write(src.join("c.axle"), "fn c_val() : i32 { return 1; }\n").unwrap();
        fs::write(
            src.join("a.axle"),
            "use crate::c::c_val;\nfn a_val() : i32 { return c_val(); }\n",
        )
        .unwrap();
        fs::write(
            src.join("b.axle"),
            "use crate::c::c_val;\nfn b_val() : i32 { return c_val(); }\n",
        )
        .unwrap();
        fs::write(
            src.join("main.axle"),
            "use crate::a::a_val;\nuse crate::b::b_val;\nfn main() : i32 { return a_val() + b_val(); }\n",
        )
        .unwrap();

        let model = discover(&src.join("main.axle"));
        let files = file_set(&model, &[], &graph::disk_read).expect("file set");
        let names: Vec<String> = files
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .collect();

        assert_eq!(
            names,
            vec!["c.axle", "a.axle", "b.axle", "main.axle"],
            "c is visited once via a, then skipped (already done) via b"
        );

        let _ = fs::remove_dir_all(src.parent().unwrap());
    }

    /// A dependency is enumerated rather than walked, so its ports have
    /// to be applied here or every backend it declares lands in one
    /// namespace — the same class declared twice, from a crate the
    /// dependent never reads the manifest of.
    #[test]
    fn test_build_unit_takes_one_port_of_a_dependency() {
        let proj = scratch_dir("dep_ports");
        fs::create_dir_all(proj.join("app/src")).unwrap();
        fs::write(
            proj.join("app/axle.toml"),
            "[package]
name = \"app\"

[dependencies]
plat = { path = \"../plat\" }
",
        )
        .unwrap();
        fs::write(
            proj.join("app/src/main.axle"),
            "fn main() : i32 { return 0; }
",
        )
        .unwrap();

        fs::create_dir_all(proj.join("plat/src/sys/win32")).unwrap();
        fs::create_dir_all(proj.join("plat/src/sys/x11")).unwrap();
        fs::write(
            proj.join("plat/axle.toml"),
            "[package]
name = \"plat\"
kind = \"lib\"

             [port.win32]
when = { os = \"windows\" }
dirs = [\"win32\"]

             [port.x11]
when = { os = \"linux\" }
dirs = [\"x11\"]
",
        )
        .unwrap();
        for dir in ["win32", "x11"] {
            fs::write(
                proj.join(format!("plat/src/sys/{dir}/screen.axle")),
                "class Screen {
    static fn width() : i32 { return 1; }
}
",
            )
            .unwrap();
        }

        let model = discover(&proj.join("app/src/main.axle"));
        let files = file_set(&model, &[], &graph::disk_read).expect("file set");
        let taken: Vec<String> = files
            .iter()
            .filter(|p| p.ends_with("screen.axle"))
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();

        assert_eq!(
            taken.len(),
            1,
            "exactly one port of the dependency: {taken:?}"
        );
        let host_dir = if cfg!(windows) { "/win32/" } else { "/x11/" };
        assert!(
            taken[0].contains(host_dir),
            "the host's port is the one taken: {taken:?}"
        );

        let _ = fs::remove_dir_all(&proj);
    }

    /// A dependency whose port table cannot be resolved must contribute none
    /// of its backends: folding them all into one namespace declares each
    /// class once per port.
    #[test]
    fn test_build_unit_drops_every_port_of_a_dependency_with_an_unresolvable_table() {
        let proj = scratch_dir("dep_ports_broken");
        fs::create_dir_all(proj.join("app/src")).unwrap();
        fs::write(
            proj.join("app/axle.toml"),
            "[package]
name = \"app\"

[dependencies]
plat = { path = \"../plat\" }
",
        )
        .unwrap();
        fs::write(
            proj.join("app/src/main.axle"),
            "fn main() : i32 { return 0; }
",
        )
        .unwrap();

        fs::create_dir_all(proj.join("plat/src/sys/win32")).unwrap();
        fs::create_dir_all(proj.join("plat/src/sys/x11")).unwrap();
        fs::write(
            proj.join("plat/axle.toml"),
            "[package]
name = \"plat\"
kind = \"lib\"

             [port.win32]
when = { os = \"windows\" }
dirs = [\"win32\"]

             [port.x11]
when = { os = \"linux\" }
dirs = [\"x11\", \"../escape\"]
",
        )
        .unwrap();
        for dir in ["win32", "x11"] {
            fs::write(
                proj.join(format!("plat/src/sys/{dir}/screen.axle")),
                "class Screen {
    static fn width() : i32 { return 1; }
}
",
            )
            .unwrap();
        }

        let model = discover(&proj.join("app/src/main.axle"));
        let files = file_set(&model, &[], &graph::disk_read).expect("file set");
        let taken: Vec<&PathBuf> = files
            .iter()
            .filter(|p| p.ends_with("screen.axle"))
            .collect();
        assert!(taken.is_empty(), "no backend of a broken table: {taken:?}");

        let _ = fs::remove_dir_all(&proj);
    }

    /// A file named directly belongs to its project's root crate, so a
    /// requested feature reaches its port selection the way it reaches the
    /// root of a directory build.
    #[test]
    fn test_file_context_with_features_selects_the_port_the_feature_enables() {
        let src = scratch_src("file_features");
        let proj = src.parent().unwrap().to_path_buf();
        for dir in ["plain", "fancy"] {
            fs::create_dir_all(src.join("platform").join(dir)).unwrap();
        }
        fs::write(
            proj.join("axle.toml"),
            "[package]
name = \"featured\"
             [features]
fancy = false
             [port.plain]
when = { os = [\"windows\", \"linux\", \"macos\"] }
dirs = [\"plain\"]
             [port.fancy]
when = { os = [\"windows\", \"linux\", \"macos\"], feature = \"fancy\" }
dirs = [\"fancy\"]
",
        )
        .unwrap();
        let entry = src.join("main.axle");
        fs::write(
            &entry,
            "fn main() : i32 { return 0; }
",
        )
        .unwrap();
        let facts = TargetFacts::host();

        let (_, without) = file_context(&entry, &facts);
        let (_, with) = file_context_with_features(&entry, &facts, &["fancy".to_string()]);
        let active = |ports: &ActivePorts| ports.active().map(|port| port.name.clone());
        assert_eq!(active(&without).as_deref(), Some("plain"));
        assert_eq!(active(&with).as_deref(), Some("fancy"));

        let _ = fs::remove_dir_all(&proj);
    }
}
