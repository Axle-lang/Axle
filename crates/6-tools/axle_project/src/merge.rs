//! Concatenation merge — the CLI's single-source translation unit.
//!
//! The CLI compiles one source string. This module walks the import
//! [`graph`](crate::graph), strips each file's local `use` lines and
//! repeat stdlib imports, rewrites module-alias qualifiers, and
//! concatenates every file — dependencies first, entry last — into one
//! source the normal pipeline compiles. Re-parsing the concatenated text
//! gives the merged program unique node ids and spans.
//!
//! A program with no local imports is returned unchanged, so single-file
//! compilation is byte-for-byte identical to the pre-merge path. The LSP
//! does NOT use this path (it keeps per-file spans via
//! [`model`](crate::model)).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use axle_hir::CrateId;

use crate::graph::{
    canon, collect_axle_files, disk_read, parse_file, visit, FileInfo, ResolveError, UseSite,
};
use crate::manifest::CrateKind;
use crate::qualifiers::strip_qualifiers;
use crate::workspace::Workspace;

/// Rebuild a file's source with the suppressed `use` declarations
/// (local imports + repeat stdlib imports) physically removed. When
/// `keep_cross_crate` is set, `use <dep>::…` lines survive for sema's
/// crate-aware resolution; otherwise they are folded in like locals.
fn strip_uses(
    src: &str,
    uses: &[UseSite],
    seen: &mut HashSet<String>,
    keep_cross_crate: bool,
) -> String {
    let remove = crate::graph::suppressed_use_ranges(uses, seen, keep_cross_crate);
    if remove.is_empty() {
        return src.to_string();
    }
    let mut out = String::with_capacity(src.len());
    let mut pos = 0usize;
    for (start, end) in remove {
        // Snap to char boundaries (and clamp to length): a stale or overrun
        // `use` span must not slice out of bounds or mid-character (mirror
        // of `blank_uses`).
        let start = crate::graph::clamp_to_char_boundary(src, start);
        let end = crate::graph::clamp_to_char_boundary(src, end);
        if start > pos {
            out.push_str(&src[pos..start]);
        }
        pos = end.max(pos);
    }
    if pos < src.len() {
        out.push_str(&src[pos..]);
    }
    out
}

/// Concatenate the cached files in `order` into one source, stripping
/// local `use` lines, de-duplicating stdlib imports, and rewriting module
/// aliases.
fn concat(order: &[PathBuf], cache: &HashMap<PathBuf, FileInfo>, keep_cross_crate: bool) -> String {
    let mut seen_use: HashSet<String> = HashSet::new();
    let mut combined = String::new();
    for file in order {
        if let Some(info) = cache.get(file) {
            combined.push_str(&format!("// ==== module: {} ====\n", file.display()));
            combined.push_str(&strip_qualifiers(
                &strip_uses(&info.source, &info.uses, &mut seen_use, keep_cross_crate),
                &info.aliases,
            ));
            combined.push_str("\n\n");
        }
    }
    combined
}

/// Resolve `entry` and its local sibling modules into one source string.
/// Returns the entry's own source unchanged when it imports no local
/// modules. Lex / parse / read failures surface as [`ResolveError`].
pub fn resolve(entry: &Path) -> Result<String, ResolveError> {
    let dir = entry
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let entry_key = canon(entry);

    let mut cache: HashMap<PathBuf, FileInfo> = HashMap::new();
    parse_file(entry, &dir, &mut cache, &HashSet::new(), &disk_read)?;

    let mut order: Vec<PathBuf> = Vec::new();
    let mut done: HashSet<PathBuf> = HashSet::new();
    let mut on_stack: HashSet<PathBuf> = HashSet::new();
    visit(entry, &cache, &mut order, &mut done, &mut on_stack);

    // No local modules → identical to the single-file path.
    if order.len() == 1 {
        return Ok(cache
            .remove(&entry_key)
            .map(|f| f.source)
            .unwrap_or_default());
    }

    Ok(concat(&order, &cache, false))
}

/// Resolve a project: every dependency's source tree merged first
/// (deps-first), then `entry` and its local-sibling closure, into one
/// translation unit. `deps` is `(name, src-root)` — the names let a
/// `use <dep>::Symbol;` be recognised and stripped like a local import,
/// since the dependency's code is folded into the same unit. A
/// dependency's own `main.axle` is skipped so it can't collide with the
/// project's `main`. Only `std::…` imports survive into the output.
pub fn resolve_project(entry: &Path, deps: &[(String, PathBuf)]) -> Result<String, ResolveError> {
    if deps.is_empty() {
        return resolve(entry);
    }
    let dep_names: HashSet<String> = deps.iter().map(|(n, _)| n.clone()).collect();

    let mut cache: HashMap<PathBuf, FileInfo> = HashMap::new();
    let mut order: Vec<PathBuf> = Vec::new();
    let mut done: HashSet<PathBuf> = HashSet::new();
    let mut on_stack: HashSet<PathBuf> = HashSet::new();

    for (_, root) in deps {
        let files: Vec<PathBuf> = collect_axle_files(root)
            .into_iter()
            .filter(|f| {
                f.file_name()
                    .map(|n| n != crate::layout::ENTRY_FILE)
                    .unwrap_or(true)
            })
            .collect();
        for f in &files {
            parse_file(f, root, &mut cache, &dep_names, &disk_read)?;
        }
        for f in &files {
            visit(f, &cache, &mut order, &mut done, &mut on_stack);
        }
    }

    let entry_dir = entry
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    parse_file(entry, &entry_dir, &mut cache, &dep_names, &disk_read)?;
    visit(entry, &cache, &mut order, &mut done, &mut on_stack);

    Ok(concat(&order, &cache, false))
}

/// One crate of a workspace build, ready for sema's crate-aware
/// front-end: its intra-crate sources merged into a single string with
/// `use <dep>::…` lines **kept** (so sema resolves them across the crate
/// boundary), plus the metadata sema needs to namespace and mangle it.
#[derive(Debug, Clone)]
pub struct CrateSource {
    /// Topological crate id (dependencies carry smaller ids).
    pub id: CrateId,
    /// Package name — the stable identity for symbol mangling.
    pub name: String,
    /// Whether the crate builds to a binary or a library.
    pub kind: CrateKind,
    /// `(alias, target)` for each direct dependency — the alias a
    /// `use <alias>::…` in this crate's source resolves against.
    pub deps: Vec<(String, CrateId)>,
    /// The crate's merged source (intra-crate imports folded in,
    /// cross-crate `use` kept).
    pub source: String,
    /// Native libraries this crate links.
    pub libs: Vec<String>,
    /// Native library search paths this crate adds.
    pub lib_paths: Vec<String>,
}

/// Resolve every crate of a [`Workspace`] into its own [`CrateSource`],
/// dependency-first. Each crate's intra-crate import closure is merged
/// into one string while `use <dep>::…` lines survive — the per-crate
/// boundary is preserved so sema can namespace each crate and resolve
/// cross-crate references, instead of the legacy whole-program flatten.
///
/// # Errors
/// [`ResolveError`] when a crate's source can't be lexed / parsed / read.
pub fn resolve_workspace(ws: &Workspace) -> Result<Vec<CrateSource>, ResolveError> {
    let mut out = Vec::with_capacity(ws.crates.len());
    for node in &ws.crates {
        let dep_names: HashSet<String> = node.deps.iter().map(|(n, _)| n.clone()).collect();
        let source = resolve_one_crate(&node.entry, &node.root, &dep_names)?;
        out.push(CrateSource {
            id: node.id,
            name: node.name.clone(),
            kind: node.kind,
            deps: node.deps.clone(),
            source,
            libs: node.libs.clone(),
            lib_paths: node.lib_paths.clone(),
        });
    }
    Ok(out)
}

/// Merge one crate's intra-crate import closure (rooted at `root`,
/// starting from `entry`) into a single source, keeping cross-crate
/// `use <dep>::…` lines. `dep_names` are the crate's dependency aliases.
fn resolve_one_crate(
    entry: &Path,
    root: &Path,
    dep_names: &HashSet<String>,
) -> Result<String, ResolveError> {
    let mut cache: HashMap<PathBuf, FileInfo> = HashMap::new();
    parse_file(entry, root, &mut cache, dep_names, &disk_read)?;

    let mut order: Vec<PathBuf> = Vec::new();
    let mut done: HashSet<PathBuf> = HashSet::new();
    let mut on_stack: HashSet<PathBuf> = HashSet::new();
    visit(entry, &cache, &mut order, &mut done, &mut on_stack);

    Ok(concat(&order, &cache, true))
}

#[cfg(test)]
mod workspace_merge_tests {
    use super::*;
    use crate::workspace::load_workspace;
    use std::fs;
    use std::process;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("axle_wsm_{}_{}", process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch");
        dir
    }

    fn write_crate(root: &Path, name: &str, manifest: &str, entry_file: &str, src: &str) {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("axle.toml"), manifest).unwrap();
        fs::write(dir.join("src").join(entry_file), src).unwrap();
    }

    #[test]
    fn test_resolve_workspace_keeps_cross_crate_use_strips_local() {
        let ws = scratch("keep_cross");
        write_crate(
            &ws,
            "mathx",
            "[package]\nname = \"mathx\"\nkind = \"lib\"\n",
            "lib.axle",
            "pub fn add(a : i32, b : i32) : i32 { return a + b; }\n",
        );
        // The app pulls a sibling module (local → stripped) AND the
        // dependency (cross-crate → kept for sema).
        let app = ws.join("app");
        fs::create_dir_all(app.join("src")).unwrap();
        fs::write(
            app.join("axle.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\nmathx = { path = \"../mathx\" }\n",
        )
        .unwrap();
        fs::write(
            app.join("src/helper.axle"),
            "fn local_helper() : i32 { return 1; }\n",
        )
        .unwrap();
        fs::write(
            app.join("src/main.axle"),
            "use crate::helper::local_helper;\nuse mathx::add;\nfn main() : i32 { return add(local_helper(), 2); }\n",
        )
        .unwrap();

        let resolved = load_workspace(&app).expect("workspace");
        let sources = resolve_workspace(&resolved).expect("resolve");

        let app_src = sources.iter().find(|c| c.name == "app").expect("app crate");
        // Cross-crate import survives for sema; intra-crate import is folded out.
        assert!(
            app_src.source.contains("use mathx::add;"),
            "cross-crate use must be kept, got:\n{}",
            app_src.source
        );
        assert!(
            !app_src.source.contains("use crate::helper"),
            "intra-crate use must be stripped, got:\n{}",
            app_src.source
        );
        // The local sibling's body is folded into the app unit.
        assert!(app_src.source.contains("fn local_helper()"));
        assert_eq!(app_src.deps.len(), 1);
        assert_eq!(app_src.deps[0].0, "mathx");

        // The library crate exposes its source with its `pub` item.
        let lib = sources
            .iter()
            .find(|c| c.name == "mathx")
            .expect("mathx crate");
        assert!(lib.source.contains("pub fn add"));

        let _ = fs::remove_dir_all(&ws);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process;

    /// Build a throwaway `src/` tree under the OS temp dir; the caller
    /// removes it. The name carries the pid + tag so parallel tests and
    /// runs don't collide.
    fn scratch_src(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("axle_proj_{}_{}", process::id(), tag))
            .join("src");
        fs::create_dir_all(&dir).expect("create scratch src");
        dir
    }

    #[test]
    fn test_resolve_crate_prefix_reaches_subfolder_module_merges() {
        let src = scratch_src("crate_ok");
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

        let merged = resolve(&src.join("main.axle")).expect("resolve ok");
        // The subfolder module is folded in, and the local `use` is stripped.
        assert!(merged.contains("fn val()"));
        assert!(!merged.contains("use crate::world::thing"));

        let _ = fs::remove_dir_all(src.parent().unwrap());
    }

    #[test]
    fn test_resolve_module_alias_strips_qualifier_keeps_strings() {
        // `use crate::config;` binds `config` as a namespace: `config::X`
        // reads are rewritten to `X`, but a `config::` inside a string is
        // left intact.
        let src = scratch_src("alias_ok");
        fs::write(src.join("config.axle"), "const WIDTH : i32 = 800;\n").unwrap();
        fs::write(
            src.join("main.axle"),
            "use crate::config;\nfn main() : i32 {\n  Console::println(\"config::WIDTH\");\n  return config::WIDTH;\n}\n",
        )
        .unwrap();

        let merged = resolve(&src.join("main.axle")).expect("resolve ok");
        assert!(merged.contains("const WIDTH"));
        assert!(!merged.contains("use crate::config"));
        // The qualified read became a bare reference …
        assert!(merged.contains("return WIDTH;"));
        // … but the string literal kept its `config::` text verbatim.
        assert!(merged.contains("\"config::WIDTH\""));

        let _ = fs::remove_dir_all(src.parent().unwrap());
    }

    #[test]
    fn test_resolve_relative_sibling_in_subfolder_resolves() {
        // A file in a subfolder importing a same-folder sibling by a bare
        // (relative) path still resolves against its own directory.
        let src = scratch_src("relative_ok");
        fs::create_dir_all(src.join("world")).unwrap();
        fs::write(
            src.join("world/helper.axle"),
            "fn helped() : i32 { return 9; }\n",
        )
        .unwrap();
        fs::write(
            src.join("world/thing.axle"),
            "use helper::helped;\nfn val() : i32 { return helped(); }\n",
        )
        .unwrap();
        fs::write(
            src.join("main.axle"),
            "use crate::world::thing::val;\nfn main() : i32 { return val(); }\n",
        )
        .unwrap();

        let merged = resolve(&src.join("main.axle")).expect("resolve ok");
        assert!(merged.contains("fn helped()"));
        assert!(merged.contains("fn val()"));

        let _ = fs::remove_dir_all(src.parent().unwrap());
    }

    #[test]
    fn test_resolve_missing_crate_module_left_unresolved_not_merged() {
        // A `crate::` path with no backing file is not a local import: it
        // is left in place (it will surface as an ordinary sema error),
        // and nothing extra is merged.
        let src = scratch_src("crate_missing");
        fs::write(
            src.join("main.axle"),
            "use crate::world::absent::val;\nfn main() : i32 { return 0; }\n",
        )
        .unwrap();

        let merged = resolve(&src.join("main.axle")).expect("resolve ok");
        // Single-file unit → returned unchanged, the `use` still present.
        assert!(merged.contains("use crate::world::absent::val"));

        let _ = fs::remove_dir_all(src.parent().unwrap());
    }

    #[test]
    fn test_resolve_dedups_repeated_stdlib_import_across_files() {
        // `seen_use` in `concat` is shared across every file of the unit:
        // the same `std::…` import repeated in a dependency and the entry
        // must survive exactly once in the merged source, or the second
        // copy would double-declare the same symbol once folded together.
        let src = scratch_src("stdlib_dedup");
        fs::write(
            src.join("helper.axle"),
            "use std::io::println;\nfn helped() : i32 { return 1; }\n",
        )
        .unwrap();
        fs::write(
            src.join("main.axle"),
            "use crate::helper::helped;\nuse std::io::println;\nfn main() : i32 { return helped(); }\n",
        )
        .unwrap();

        let merged = resolve(&src.join("main.axle")).expect("resolve ok");
        let occurrences = merged.matches("use std::io::println;").count();
        assert_eq!(
            occurrences, 1,
            "the repeated stdlib import must be deduplicated, got:\n{merged}"
        );
        // The local import is always stripped regardless of dedup.
        assert!(!merged.contains("use crate::helper::helped"));
        assert!(merged.contains("fn helped()"));

        let _ = fs::remove_dir_all(src.parent().unwrap());
    }
}
