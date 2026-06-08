//! Local-module resolution — gather an entry `.axle` file and the
//! modules it imports into a single translation unit.
//!
//! The pipeline compiles one source string. A `use <module>::<symbol>;`
//! whose leading path segment is not the `std` root is a **local
//! import**. Its module path (every segment but the imported symbol)
//! resolves to a sibling file relative to the importing file's own
//! folder — `<a>::<b>` → `<file-dir>/<a>/<b>.axle` — unless it begins
//! with the `crate` root, which (like Rust) resolves from the package's
//! source **root** instead: `crate::<a>::<b>` → `<root>/<a>/<b>.axle`.
//! That lets a file in a subfolder reach a module elsewhere in the
//! package. The resolved file is read, its own imports resolved
//! transitively, and every file is concatenated — dependencies first,
//! entry last — into one source the normal pipeline then compiles.
//!
//! The merged unit is one namespace: every top-level class / function
//! is visible across all files, so the local `use` lines are stripped
//! (they declared the dependency; resolution is by the shared
//! namespace). Duplicate `std::…` imports are de-duplicated so the unit
//! imports each stdlib symbol once. Re-parsing the concatenated source
//! gives the merged program unique node ids and spans that line up with
//! the text diagnostics render against.
//!
//! A program with no local imports is returned unchanged, so
//! single-file compilation is byte-for-byte identical to before.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use axle_ast::DeclarationKind;
use axle_diagnostics::SourceMap;
use axle_lexer::tokenize_with_source;

use crate::errors;

mod qualifiers;
use qualifiers::strip_qualifiers;

/// One top-level `use …;` occurrence in a file.
struct UseSite {
    /// Byte range of the whole declaration (covers `use` … `;`).
    start: usize,
    end: usize,
    /// `true` when the import resolves to a sibling `.axle` file.
    local: bool,
    /// De-duplication key (path + tree shape) for stdlib imports.
    sig: String,
}

/// The parsed view of one file the merge needs.
struct FileInfo {
    source: String,
    uses: Vec<UseSite>,
    /// Sibling files this file imports, as canonical paths.
    deps: Vec<PathBuf>,
    /// Module aliases bound by a module import (`use crate::config;` →
    /// `config`). Each one's `alias::` qualifier is stripped from this
    /// file's source at merge time, since the unit is one flat namespace.
    aliases: Vec<String>,
}

/// Canonicalise for use as a stable cache key; fall back to the raw
/// path when the file can't be canonicalised yet.
fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The file a `use` path resolves to, or `None` when the path is a
/// stdlib import (`std::…`) or no matching file exists. A `crate`-rooted
/// path resolves its remaining segments from the package `root`; any
/// other path resolves relative to the importing file's `dir`. Segments
/// map to `<base>/<seg>/…/<seg>.axle`.
fn local_module_file(dir: &Path, root: &Path, segs: &[&str]) -> Option<PathBuf> {
    let first = *segs.first()?;
    if first == "std" {
        return None;
    }
    let (base, parts): (&Path, &[&str]) = if first == "crate" {
        (root, &segs[1..])
    } else {
        (dir, segs)
    };
    let mut p = base.to_path_buf();
    for s in parts {
        p.push(s);
    }
    p.set_extension("axle");
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

/// Lex + parse one file, recording its `use` sites and local
/// dependencies, then recurse into those dependencies. Relative imports
/// resolve against the file's own folder; `crate`-rooted imports resolve
/// against `root` (the package source root), which stays constant across
/// the recursion. Diagnostics for a lex / parse failure are printed
/// against that file's own source.
fn parse_file(
    file: &Path,
    root: &Path,
    cache: &mut HashMap<PathBuf, FileInfo>,
    dep_names: &HashSet<String>,
) -> Result<(), ()> {
    let key = canon(file);
    if cache.contains_key(&key) {
        return Ok(());
    }
    let dir = file
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.to_path_buf());

    let path_str = file.to_string_lossy().to_string();
    let source = match fs::read_to_string(file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read module `{}`: {}", path_str, e);
            return Err(());
        }
    };

    let mut source_map = SourceMap::new();
    let sid = source_map.add_file(file.to_path_buf(), source.clone());
    let tokens = match tokenize_with_source(&source, sid) {
        Ok(t) => t,
        Err(es) => {
            errors::print_lex_errors(&path_str, &source, &es);
            return Err(());
        }
    };
    let program = match axle_parser::parse(tokens) {
        Ok(p) => p,
        Err(es) => {
            errors::print_parse_errors(&path_str, &source, &es);
            return Err(());
        }
    };

    let mut uses = Vec::new();
    let mut deps = Vec::new();
    let mut aliases = Vec::new();
    for decl in &program.declarations {
        if let DeclarationKind::Use(u) = &decl.kind {
            let segs: Vec<&str> = u.path.iter().map(|s| s.name.as_str()).collect();
            let start = u.span.start() as usize;
            let end = u.span.end() as usize;
            let sig = format!("{}|{:?}", segs.join("::"), u.tree);

            // Module import — `use crate::config;`: the WHOLE path (prefix
            // segments + the trailing leaf) names a module file. Bind the
            // leaf (or its `as` alias) as a namespace whose `alias::`
            // qualifiers are stripped from this file, and merge the module.
            if let axle_ast::declaration::UseTree::Leaf { name, alias, .. } = &u.tree {
                let mut full = segs.clone();
                full.push(name.as_str());
                if let Some(mf) = local_module_file(&dir, root, &full) {
                    deps.push(canon(&mf));
                    aliases.push(alias.clone().unwrap_or_else(|| name.clone()));
                    uses.push(UseSite {
                        start,
                        end,
                        local: true,
                        sig,
                    });
                    continue;
                }
            }

            // Symbol import — `use crate::config::WIDTH;`: the prefix names
            // the module file, the leaf/group names the imported symbols.
            // A `use` targets in-project code when it names a sibling
            // module file OR a declared dependency (`use <dep>::…`); both
            // are merged, so the line is stripped. Only `std::…` survives.
            let module_file = local_module_file(&dir, root, &segs);
            let local = module_file.is_some()
                || segs
                    .first()
                    .map(|s| dep_names.contains(*s))
                    .unwrap_or(false);
            if let Some(mf) = module_file {
                deps.push(canon(&mf));
            }
            uses.push(UseSite {
                start,
                end,
                local,
                sig,
            });
        }
    }

    let dep_files = deps.clone();
    cache.insert(
        key,
        FileInfo {
            source,
            uses,
            deps,
            aliases,
        },
    );
    for dep in dep_files {
        parse_file(&dep, root, cache, dep_names)?;
    }
    Ok(())
}

/// Post-order (dependencies first, entry last) over the import graph.
/// A cycle edge is skipped rather than followed, so mutually-importing
/// files still produce a usable ordering.
fn visit(
    file: &Path,
    cache: &HashMap<PathBuf, FileInfo>,
    order: &mut Vec<PathBuf>,
    done: &mut HashSet<PathBuf>,
    on_stack: &mut HashSet<PathBuf>,
) {
    let key = canon(file);
    if done.contains(&key) || on_stack.contains(&key) {
        return;
    }
    on_stack.insert(key.clone());
    if let Some(info) = cache.get(&key) {
        for dep in info.deps.clone() {
            visit(&dep, cache, order, done, on_stack);
        }
    }
    on_stack.remove(&key);
    done.insert(key.clone());
    order.push(key);
}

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

/// Resolve `entry` and its local sibling modules into one source
/// string. Returns the entry's own source unchanged when it imports no
/// local modules. Lex / parse failures in any module are printed and
/// surface as `Err(())`.
#[allow(clippy::result_unit_err)]
pub fn resolve(entry: &Path) -> Result<String, ()> {
    let dir = entry
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let entry_key = canon(entry);

    let mut cache: HashMap<PathBuf, FileInfo> = HashMap::new();
    parse_file(entry, &dir, &mut cache, &HashSet::new())?;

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

    let mut seen_use: HashSet<String> = HashSet::new();
    let mut combined = String::new();
    for file in &order {
        if let Some(info) = cache.get(file) {
            combined.push_str(&format!("// ==== module: {} ====\n", file.display()));
            combined.push_str(&strip_qualifiers(
                &strip_uses(&info.source, &info.uses, &mut seen_use),
                &info.aliases,
            ));
            combined.push_str("\n\n");
        }
    }
    Ok(combined)
}

/// Every `.axle` file under `dir` (recursively), sorted for a stable
/// merge order. A missing directory yields an empty list — the absent
/// symbols then surface as ordinary sema errors.
fn collect_axle_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_axle(dir, &mut out);
    out.sort();
    out
}

fn walk_axle(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            walk_axle(&p, out);
        } else if p.extension().map(|x| x == "axle").unwrap_or(false) {
            out.push(p);
        }
    }
}

/// Resolve a project: every dependency's source tree merged first
/// (deps-first), then `entry` and its local-sibling closure, into one
/// translation unit. `deps` is `(name, src-root)` — the names let a
/// `use <dep>::Symbol;` be recognised and stripped like a local import,
/// since the dependency's code is folded into the same unit. A
/// dependency's own `main.axle` is skipped so it can't collide with the
/// project's `main`. Only `std::…` imports survive into the output.
#[allow(clippy::result_unit_err)]
pub fn resolve_project(entry: &Path, deps: &[(String, PathBuf)]) -> Result<String, ()> {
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
            parse_file(f, root, &mut cache, &dep_names)?;
        }
        for f in &files {
            visit(f, &cache, &mut order, &mut done, &mut on_stack);
        }
    }

    let entry_dir = entry
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    parse_file(entry, &entry_dir, &mut cache, &dep_names)?;
    visit(entry, &cache, &mut order, &mut done, &mut on_stack);

    let mut seen_use: HashSet<String> = HashSet::new();
    let mut combined = String::new();
    for file in &order {
        if let Some(info) = cache.get(file) {
            combined.push_str(&format!("// ==== module: {} ====\n", file.display()));
            combined.push_str(&strip_qualifiers(
                &strip_uses(&info.source, &info.uses, &mut seen_use),
                &info.aliases,
            ));
            combined.push_str("\n\n");
        }
    }
    Ok(combined)
}

#[cfg(test)]
mod tests {
    use super::*;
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
