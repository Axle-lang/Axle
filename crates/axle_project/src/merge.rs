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

use crate::graph::{
    canon, collect_axle_files, disk_read, parse_file, visit, FileInfo, ResolveError, UseSite,
};

mod qualifiers;
use qualifiers::strip_qualifiers;

/// Rebuild a file's source with local `use` lines removed and any
/// repeat stdlib `use` (already emitted by an earlier file) dropped.
fn strip_uses(src: &str, uses: &[UseSite], seen: &mut HashSet<String>) -> String {
    let mut sorted: Vec<&UseSite> = uses.iter().collect();
    sorted.sort_by_key(|u| u.start);

    let mut remove: Vec<(usize, usize)> = Vec::new();
    for u in sorted {
        // Drop local imports always; drop a stdlib import only when an
        // earlier file already emitted the same one. The `||` short-
        // circuits on a local import, so `seen` records stdlib sigs only.
        if u.local || !seen.insert(u.sig.clone()) {
            remove.push((u.start, u.end));
        }
    }
    if remove.is_empty() {
        return src.to_string();
    }

    let mut out = String::with_capacity(src.len());
    let mut pos = 0usize;
    for (start, end) in remove {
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
fn concat(order: &[PathBuf], cache: &HashMap<PathBuf, FileInfo>) -> String {
    let mut seen_use: HashSet<String> = HashSet::new();
    let mut combined = String::new();
    for file in order {
        if let Some(info) = cache.get(file) {
            combined.push_str(&format!("// ==== module: {} ====\n", file.display()));
            combined.push_str(&strip_qualifiers(
                &strip_uses(&info.source, &info.uses, &mut seen_use),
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

    Ok(concat(&order, &cache))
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
            .filter(|f| f.file_name().map(|n| n != "main.axle").unwrap_or(true))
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

    Ok(concat(&order, &cache))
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
            "use crate::config;\nfn main() : i32 {\n  Console.println(\"config::WIDTH\");\n  return config::WIDTH;\n}\n",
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
}
