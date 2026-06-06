//! Local-module resolution — gather an entry `.axle` file and the
//! sibling modules it imports into a single translation unit.
//!
//! The pipeline compiles one source string. A `use <module>::<symbol>;`
//! whose leading path segment names a sibling `.axle` file (anything
//! other than the `std` root) is a **local import**: that file is read,
//! its own imports resolved transitively, and every file is
//! concatenated — dependencies first, entry last — into one source the
//! normal pipeline then compiles.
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
}

/// Canonicalise for use as a stable cache key; fall back to the raw
/// path when the file can't be canonicalised yet.
fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The sibling file a `use` path resolves to, or `None` when the path
/// is a stdlib import (`std::…`) or no matching file exists. The path
/// segments map to `<dir>/<seg>/…/<seg>.axle`.
fn local_module_file(dir: &Path, segs: &[&str]) -> Option<PathBuf> {
    let first = *segs.first()?;
    if first == "std" {
        return None;
    }
    let mut p = dir.to_path_buf();
    for s in segs {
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
/// dependencies, then recurse into those dependencies. Diagnostics for
/// a lex / parse failure are printed against that file's own source.
fn parse_file(
    file: &Path,
    dir: &Path,
    cache: &mut HashMap<PathBuf, FileInfo>,
) -> Result<(), ()> {
    let key = canon(file);
    if cache.contains_key(&key) {
        return Ok(());
    }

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
    for decl in &program.declarations {
        if let DeclarationKind::Use(u) = &decl.kind {
            let segs: Vec<&str> = u.path.iter().map(|s| s.name.as_str()).collect();
            let module_file = local_module_file(dir, &segs);
            let local = module_file.is_some();
            if let Some(mf) = module_file {
                deps.push(canon(&mf));
            }
            uses.push(UseSite {
                start: u.span.start() as usize,
                end: u.span.end() as usize,
                local,
                sig: format!("{}|{:?}", segs.join("::"), u.tree),
            });
        }
    }

    let dep_files = deps.clone();
    cache.insert(key, FileInfo { source, uses, deps });
    for dep in dep_files {
        parse_file(&dep, dir, cache)?;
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
    parse_file(entry, &dir, &mut cache)?;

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
            combined.push_str(&strip_uses(&info.source, &info.uses, &mut seen_use));
            combined.push_str("\n\n");
        }
    }
    Ok(combined)
}
