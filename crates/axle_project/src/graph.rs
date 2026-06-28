//! Import-discovery graph — which file imports which.
//!
//! Lex + parse each `.axle` file only far enough to read its top-level
//! `use …;` declarations, classify each as a local (sibling file) or
//! stdlib import, and recurse into the local ones. The result is a cache
//! of [`FileInfo`] plus a post-order [`visit`] that yields a
//! dependency-first ordering.
//!
//! Resolution follows the file structure: a `use <a>::<b>;` whose leading
//! segment is not `std` is local. Its module path (every segment but the
//! imported leaf) maps to a sibling file — `<a>::<b>` →
//! `<file-dir>/a/b.axle` — unless it begins with `crate`, which resolves
//! the remaining segments from the package source `root` instead:
//! `crate::<a>::<b>` → `<root>/a/b.axle`.
//!
//! Entry/exit: pure over a `read` closure (so the LSP can feed an unsaved
//! buffer for the active file); failures surface as [`ResolveError`] data,
//! never printed here.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use axle_ast::DeclarationKind;
use axle_diagnostics::SourceId;
use axle_lexer::tokenize_recovering;

/// A lex / parse / read failure for one module, returned as data so the
/// caller (CLI or LSP) renders it however it likes.
#[derive(Debug)]
pub enum ResolveError {
    /// The file could not be read from disk (or the override closure).
    Read { path: PathBuf, msg: String },
    /// Lexing failed; carries the file's source for diagnostic rendering.
    Lex {
        path: PathBuf,
        source: String,
        errors: Vec<axle_lexer::LexError>,
    },
    /// Parsing failed; carries the file's source for diagnostic rendering.
    Parse {
        path: PathBuf,
        source: String,
        errors: Vec<axle_parser::ParseError>,
    },
}

/// Reads a file's text. Defaults to disk; the LSP overrides it so the
/// active document is served from its in-memory rope rather than stale
/// disk content.
pub type ReadFn<'a> = dyn Fn(&Path) -> std::io::Result<String> + 'a;

/// How a top-level `use …;` is treated when forming a translation unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UseKind {
    /// Resolves to a sibling / `crate::` file **in the same crate**. The
    /// imported code is folded into this unit, so the line is always
    /// stripped (resolution is by the shared intra-crate namespace).
    Local,
    /// Names a declared cross-crate dependency (`use <dep>::…`). Stripped
    /// by the legacy flatten merge; **kept** by the per-crate workspace
    /// merge so sema's crate-aware resolution can see and resolve it.
    CrossCrate,
    /// Anything preserved verbatim into the unit (`std::…`, or a path
    /// that resolves to nothing and will surface as a sema error),
    /// de-duplicated by [`UseSite::sig`].
    Kept,
}

/// One top-level `use …;` occurrence in a file.
pub(crate) struct UseSite {
    /// Byte range of the whole declaration (covers `use` … `;`).
    pub start: usize,
    pub end: usize,
    /// How this import is handled when forming the unit.
    pub kind: UseKind,
    /// De-duplication key (path + tree shape) for kept imports.
    pub sig: String,
}

/// The parsed view of one file the merge / model needs.
pub(crate) struct FileInfo {
    pub source: String,
    pub uses: Vec<UseSite>,
    /// Sibling files this file imports, as canonical paths.
    pub deps: Vec<PathBuf>,
    /// Module aliases bound by a module import (`use crate::config;` →
    /// `config`). Each one's `alias::` qualifier is stripped from this
    /// file's source at merge time, since the unit is one flat namespace.
    pub aliases: Vec<String>,
}

/// Canonicalise for use as a stable cache key; fall back to the raw
/// path when the file can't be canonicalised yet.
pub fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Byte ranges of the `use` declarations to suppress when forming a
/// translation unit. Local imports are always suppressed (resolution is
/// by the shared intra-crate namespace); a `Kept` import is suppressed
/// only as a duplicate (`seen` records its signature); a cross-crate
/// import is suppressed unless `keep_cross_crate` is set (the per-crate
/// workspace merge keeps it for sema, the legacy flatten merge folds it
/// in). Ranges are sorted by start. Shared by the CLI's delete-merge
/// ([`merge`](crate::merge)) and the LSP's blank-in-place unit
/// ([`unit`](crate::unit)).
pub(crate) fn suppressed_use_ranges(
    uses: &[UseSite],
    seen: &mut HashSet<String>,
    keep_cross_crate: bool,
) -> Vec<(usize, usize)> {
    let mut sorted: Vec<&UseSite> = uses.iter().collect();
    sorted.sort_by_key(|u| u.start);
    sorted
        .into_iter()
        .filter(|u| match u.kind {
            UseKind::Local => true,
            UseKind::CrossCrate => !keep_cross_crate,
            UseKind::Kept => !seen.insert(u.sig.clone()),
        })
        .map(|u| (u.start, u.end))
        .collect()
}

/// The directory a `use` path's segments name, for enumerating modules.
/// A `crate`-rooted path resolves from the package `root`; any other path
/// resolves relative to the importing file's `dir`. The `std` root has no
/// local directory.
pub fn module_dir_for(dir: &Path, root: &Path, segs: &[&str]) -> Option<PathBuf> {
    let first = *segs.first()?;
    if first == crate::layout::SEG_STD {
        return None;
    }
    let (base, parts): (&Path, &[&str]) = if first == crate::layout::SEG_CRATE {
        (root, &segs[1..])
    } else {
        (dir, segs)
    };
    let mut p = base.to_path_buf();
    for s in parts {
        p.push(s);
    }
    Some(p)
}

/// The file a `use` path resolves to, or `None` when the path is a
/// stdlib import (`std::…`) or no matching file exists. Segments map to
/// `<base>/<seg>/…/<seg>.axle`.
pub(crate) fn local_module_file(dir: &Path, root: &Path, segs: &[&str]) -> Option<PathBuf> {
    let mut p = module_dir_for(dir, root, segs)?;
    p.set_extension(crate::layout::AXLE_EXT);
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
/// the recursion. A lex / parse / read failure surfaces as
/// [`ResolveError`].
pub(crate) fn parse_file(
    file: &Path,
    root: &Path,
    cache: &mut HashMap<PathBuf, FileInfo>,
    dep_names: &HashSet<String>,
    read: &ReadFn<'_>,
) -> Result<(), ResolveError> {
    let key = canon(file);
    if cache.contains_key(&key) {
        return Ok(());
    }
    let dir = file
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.to_path_buf());

    let source = read(file).map_err(|e| ResolveError::Read {
        path: file.to_path_buf(),
        msg: e.to_string(),
    })?;

    // This parse only reads top-level `use` declarations for their byte
    // ranges; none of its spans reach a `SourceMap`, so the tokens carry
    // the anonymous (non-file) source id rather than a real file id.
    //
    // It recovers from lex / parse errors instead of bailing: the `use`
    // declarations sit at the head of the file and survive a typo deeper in
    // the body, so a single bad token (a missing `;`, a stray character)
    // must not hide the file's imports. Bailing here would drop every
    // sibling module from the compilation unit, leaving the IDE to resolve
    // the active file alone — which reddens every cross-file reference. The
    // genuine syntax diagnostics are produced by the real compile / analysis
    // pass over each file, not by this dependency-discovery scan.
    let (tokens, _lex_errors) = tokenize_recovering(&source, SourceId::ANONYMOUS);
    let (program, _parse_errors) = axle_parser::parse_recovering(tokens);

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
                        kind: UseKind::Local,
                        sig,
                    });
                    continue;
                }
            }

            // Symbol import — `use crate::config::WIDTH;`: the prefix names
            // the module file, the leaf/group names the imported symbols.
            // A sibling module file in this crate is `Local` (folded in,
            // stripped); a leading segment naming a declared dependency is
            // `CrossCrate` (kept for sema's crate-aware resolution by the
            // workspace merge); anything else (`std::…` or an unresolved
            // path) is `Kept` verbatim.
            let module_file = local_module_file(&dir, root, &segs);
            let kind = if let Some(mf) = &module_file {
                deps.push(canon(mf));
                UseKind::Local
            } else if segs
                .first()
                .map(|s| dep_names.contains(*s))
                .unwrap_or(false)
            {
                UseKind::CrossCrate
            } else {
                UseKind::Kept
            };
            uses.push(UseSite {
                start,
                end,
                kind,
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
        parse_file(&dep, root, cache, dep_names, read)?;
    }
    Ok(())
}

/// Post-order (dependencies first, entry last) over the import graph.
/// A cycle edge is skipped rather than followed, so mutually-importing
/// files still produce a usable ordering.
pub(crate) fn visit(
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

/// Every `.axle` file under `dir` (recursively), sorted for a stable
/// merge order. A missing directory yields an empty list — the absent
/// symbols then surface as ordinary sema errors.
pub(crate) fn collect_axle_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_axle(dir, &mut out);
    out.sort();
    out
}

fn walk_axle(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            walk_axle(&p, out);
        } else if p
            .extension()
            .map(|x| x == crate::layout::AXLE_EXT)
            .unwrap_or(false)
        {
            out.push(p);
        }
    }
}

/// Read a file from disk — the default [`ReadFn`] when no override is
/// needed (the CLI path).
pub fn disk_read(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}
