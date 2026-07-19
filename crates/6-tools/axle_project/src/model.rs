//! Project model for the LSP — discover a project from any file, then
//! enumerate its compilation unit's files without merging them.
//!
//! Unlike [`merge`](crate::merge) (which concatenates for the CLI), this
//! returns the *list* of files so the LSP can lex/parse each with its own
//! [`SourceId`](axle_diagnostics::SourceId) and keep per-file spans for
//! cross-file navigation. The crate root used for `crate::` resolution is
//! the directory holding the entry file (the package `src/`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::graph::{canon, collect_axle_files, parse_file, visit, FileInfo, ReadFn, ResolveError};
use crate::manifest::{FmtSection, Manifest};

/// A discovered project: where `crate::` resolves from, the manifest
/// entry, and its path dependencies. Cheap to clone; cached by the LSP.
#[derive(Debug, Clone)]
pub struct ProjectModel {
    /// Crate root — the directory `crate::…` resolves against (the
    /// package `src/`, or the entry file's own directory when loose).
    pub root: PathBuf,
    /// The entry source file (`src/main.axle` by default).
    pub entry: PathBuf,
    /// Path dependencies as `(name, src-root)` from the manifest.
    pub deps: Vec<(String, PathBuf)>,
    /// Formatter overrides from the manifest's `[fmt]` table. Default
    /// (all-absent) when there is no manifest. The drivers convert this to
    /// an `axle_fmt::FmtConfig`.
    pub fmt: FmtSection,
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

/// Try to find and load an `axle.toml` in an ancestor directory.
fn discover_manifest(file: &Path) -> Option<ProjectModel> {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d.join(crate::manifest::MANIFEST_FILE).is_file() {
            // The nearest manifest owns the file even when malformed —
            // degrade to a no-deps model on its package layout instead of
            // re-rooting at some other ancestor (the CLI surfaces the
            // manifest error for this same directory).
            let Ok(manifest) = Manifest::load(d) else {
                let src = d.join(crate::layout::SRC_DIR);
                // No manifest to read the crate kind from — pick the entry
                // by presence so a lib (only `src/lib.axle`, no `main.axle`)
                // with a malformed manifest still resolves its import
                // closure instead of pointing at a non-existent `main.axle`.
                let entry_file = if !src.join(crate::layout::ENTRY_FILE).is_file()
                    && src.join(crate::layout::LIB_ENTRY_FILE).is_file()
                {
                    crate::layout::LIB_ENTRY_FILE
                } else {
                    crate::layout::ENTRY_FILE
                };
                return Some(ProjectModel {
                    entry: canon(&src.join(entry_file)),
                    root: canon(&src),
                    deps: Vec::new(),
                    fmt: FmtSection::default(),
                });
            };
            let entry = canon(&manifest.entry_path(d));
            let root = entry
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| d.to_path_buf());
            let deps = manifest.dependency_roots(d);
            let fmt = manifest.fmt.clone();
            return Some(ProjectModel {
                root,
                entry,
                deps,
                fmt,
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
        if d.file_name()
            .map(|n| n == crate::layout::SRC_DIR)
            .unwrap_or(false)
        {
            let main = d.join(crate::layout::ENTRY_FILE);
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
/// caller (the LSP's span-preserving [`unit`](crate::unit)) can reuse the
/// per-file use-sites without re-parsing. `read` lets the caller serve the
/// active file from an unsaved buffer.
pub(crate) fn build_unit(
    model: &ProjectModel,
    extra_roots: &[PathBuf],
    read: &ReadFn<'_>,
) -> Result<(Vec<PathBuf>, HashMap<PathBuf, FileInfo>), ResolveError> {
    let dep_names: HashSet<String> = model.deps.iter().map(|(n, _)| n.clone()).collect();
    let mut cache: HashMap<PathBuf, FileInfo> = HashMap::new();
    let mut order: Vec<PathBuf> = Vec::new();
    let mut done: HashSet<PathBuf> = HashSet::new();
    let mut on_stack: HashSet<PathBuf> = HashSet::new();

    for (_, root) in &model.deps {
        let files: Vec<PathBuf> = collect_axle_files(root)
            .into_iter()
            .filter(|f| {
                f.file_name()
                    .map(|n| n != crate::layout::ENTRY_FILE)
                    .unwrap_or(true)
            })
            .collect();
        for f in &files {
            parse_file(f, root, &mut cache, &dep_names, read)?;
        }
        for f in &files {
            visit(f, &cache, &mut order, &mut done, &mut on_stack);
        }
    }

    if model.entry.is_file() {
        parse_file(&model.entry, &model.root, &mut cache, &dep_names, read)?;
        visit(&model.entry, &cache, &mut order, &mut done, &mut on_stack);
    }

    for extra in extra_roots {
        parse_file(extra, &model.root, &mut cache, &dep_names, read)?;
        visit(extra, &cache, &mut order, &mut done, &mut on_stack);
    }

    Ok((order, cache))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process;

    fn scratch_src(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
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
        let files = file_set(&model, &[], &crate::graph::disk_read).expect("file set");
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
        let dir = std::env::temp_dir().join(format!("axle_model_proj_{}_{}", process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch project");
        dir
    }

    #[test]
    fn test_discover_manifest_reads_entry_and_path_deps_exactly() {
        // `discover_manifest` must resolve `root`/`entry` from the
        // manifest's own package layout, and translate every
        // `[dependencies]` path entry into `(name, <dep>/src)` — a
        // dropped or misnamed dependency here silently drops that
        // crate's whole source tree from the build.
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
        assert_eq!(model.deps[0].0, "mathx");
        // The dependency root is `d.join(path)/src` — the code does not run
        // it through `canon`, so its literal form is platform-dependent (a
        // verbatim base folds the `../mathx` segment, a plain base keeps it).
        // Assert the resolved identity instead: it must point at the sibling
        // crate's `src` regardless of how the join spells it.
        assert_eq!(canon(&model.deps[0].1), canon(&proj.join("mathx/src")));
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

    #[test]
    fn test_build_unit_diamond_import_dedups_shared_dependency() {
        // main imports both `a` and `b`; both import the shared sibling
        // `c`. The post-order walk's `done` set must dedup `c` to a single
        // occurrence — a regression here would either duplicate `c`'s
        // declarations (redefinition errors) or, worse, order it after one
        // of its dependents.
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
        let files = file_set(&model, &[], &crate::graph::disk_read).expect("file set");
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
}
