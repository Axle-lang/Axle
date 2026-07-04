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
    /// The import chain exceeded [`limits::MAX_IMPORT_DEPTH`]. Cycles are
    /// broken by the parse cache, so this only fires on a pathologically
    /// deep *acyclic* chain — a guard against a stack-overflow DoS rather
    /// than a real project shape.
    ImportTooDeep { path: PathBuf, depth: u32 },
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

/// Canonicalise for use as a stable cache key; on failure fall back to a
/// deterministic *lexical* normalisation (never the raw path), so the same
/// file reached once via a canonicalising path and once via a transiently
/// failing one cannot mint two divergent keys and get merged twice.
pub fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| lexical_normalize(p))
}

/// Deterministic lexical path normalisation used only on the
/// `canonicalize`-failed fallback: collapse `.` components and fold `..`
/// against a preceding normal component, normalising separators. Symlinks
/// are not resolved here (a successful `canonicalize` would have), but the
/// mapping is stable — the point is a single cache key per file.
fn lexical_normalize(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                _ => out.push(".."),
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Snap `i` down to the nearest UTF-8 char boundary at or below it, also
/// clamping to `s.len()`. A `use`-span byte index restored from a stale or
/// overrun edit could otherwise fall mid-character and panic a `&s[..i]`
/// slice; snapping keeps the slice valid. Spans normally land on ASCII
/// `use`…`;` boundaries, so this is a no-op on well-formed input.
pub(crate) fn clamp_to_char_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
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

/// The immutable resolution environment threaded through a `use` tree
/// walk: the importing file's own directory (for relative imports), the
/// package source root (for `crate`-rooted imports), and the set of
/// declared cross-crate dependency names.
struct UseResolveCtx<'a> {
    dir: &'a Path,
    root: &'a Path,
    dep_names: &'a HashSet<String>,
}

/// Classify one terminal `use` endpoint `prefix::name`, pushing every
/// resolved local module into `deps` (and its binding name / `as` alias
/// into `aliases` for a plain module import). A module import — the whole
/// `prefix::name` names a sibling `.axle` file — returns [`UseKind::Local`].
/// Otherwise `prefix` names the module and `name` a symbol inside it: a
/// resolvable sibling module is `Local` (folded in), a leading declared
/// dependency is [`UseKind::CrossCrate`], anything else is [`UseKind::Kept`].
fn classify_leaf(
    name: &str,
    alias: &Option<String>,
    prefix: &[&str],
    ctx: &UseResolveCtx<'_>,
    deps: &mut Vec<PathBuf>,
    aliases: &mut Vec<String>,
) -> UseKind {
    let mut full = prefix.to_vec();
    full.push(name);
    if let Some(mf) = local_module_file(ctx.dir, ctx.root, &full) {
        deps.push(canon(&mf));
        aliases.push(alias.clone().unwrap_or_else(|| name.to_string()));
        return UseKind::Local;
    }
    if let Some(mf) = local_module_file(ctx.dir, ctx.root, prefix) {
        deps.push(canon(&mf));
        return UseKind::Local;
    }
    if prefix
        .first()
        .map(|s| ctx.dep_names.contains(*s))
        .unwrap_or(false)
    {
        UseKind::CrossCrate
    } else {
        UseKind::Kept
    }
}

/// The strip kind for a whole `{ … }` group from its endpoints' kinds:
/// `Local` only when every endpoint is local (the line folds in and is
/// stripped), `CrossCrate` when they are uniformly cross-crate, and
/// `Kept` for a mixed or unresolved group (kept verbatim so the
/// unresolved paths surface as ordinary sema errors). An empty group —
/// rejected upstream by the parser — degenerates to `Local`.
fn reduce_group_kind(kinds: &[UseKind]) -> UseKind {
    if kinds.iter().all(|k| *k == UseKind::Local) {
        UseKind::Local
    } else if kinds.iter().all(|k| *k == UseKind::CrossCrate) {
        UseKind::CrossCrate
    } else {
        UseKind::Kept
    }
}

/// Recursively classify every endpoint of a `use` tree, folding each
/// resolved local module into `deps`/`aliases` and returning the strip
/// [`UseKind`] for the whole declaration. `prefix` is the segment path
/// shared by every endpoint — the declaration's `path`, extended by each
/// `Nested` segment as the walk descends a `{ … }` group. A bare `Leaf`
/// (e.g. `use crate::config;`) and a group leaf are classified
/// identically; a group's kind is folded via [`reduce_group_kind`].
fn classify_use_tree(
    tree: &axle_ast::declaration::UseTree,
    prefix: &[&str],
    ctx: &UseResolveCtx<'_>,
    deps: &mut Vec<PathBuf>,
    aliases: &mut Vec<String>,
) -> UseKind {
    use axle_ast::declaration::{UseItem, UseTree};
    match tree {
        UseTree::Leaf { name, alias, .. } => classify_leaf(name, alias, prefix, ctx, deps, aliases),
        UseTree::Group(items) => {
            let kinds: Vec<UseKind> = items
                .iter()
                .map(|item| match item {
                    UseItem::Leaf { name, alias, .. } => {
                        classify_leaf(name, alias, prefix, ctx, deps, aliases)
                    }
                    UseItem::Nested { segment, tree } => {
                        let mut nested = prefix.to_vec();
                        nested.push(segment.name.as_str());
                        classify_use_tree(tree, &nested, ctx, deps, aliases)
                    }
                })
                .collect();
            reduce_group_kind(&kinds)
        }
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
    parse_file_at_depth(file, root, cache, dep_names, read, 0)
}

/// Hard cap on the file-import chain depth (`a use b; b use c; …`). Import
/// cycles are already broken by the parse cache; this bounds a deep
/// *acyclic* chain (thousands of files) that would otherwise grow the
/// recursion stack unbounded — a stack-overflow DoS on a generated /
/// adversarial project. Project-internal (not shared with sema/codegen),
/// so it lives here rather than in `axle_common::limits`. Far past any real
/// project's depth; exceeding it surfaces `ResolveError::ImportTooDeep`.
const MAX_IMPORT_DEPTH: u32 = 512;

/// Depth-carrying body of [`parse_file`]. `depth` is the length of the
/// import chain walked so far; it bounds the recursion at
/// [`MAX_IMPORT_DEPTH`] so a deep acyclic chain surfaces a typed error
/// instead of overflowing the stack.
fn parse_file_at_depth(
    file: &Path,
    root: &Path,
    cache: &mut HashMap<PathBuf, FileInfo>,
    dep_names: &HashSet<String>,
    read: &ReadFn<'_>,
    depth: u32,
) -> Result<(), ResolveError> {
    if depth > MAX_IMPORT_DEPTH {
        return Err(ResolveError::ImportTooDeep {
            path: file.to_path_buf(),
            depth,
        });
    }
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
    let ctx = UseResolveCtx {
        dir: &dir,
        root,
        dep_names,
    };
    for decl in &program.declarations {
        if let DeclarationKind::Use(u) = &decl.kind {
            let segs: Vec<&str> = u.path.iter().map(|s| s.name.as_str()).collect();
            let start = u.span.start() as usize;
            let end = u.span.end() as usize;
            let sig = crate::use_sig::canonical_use_sig(&segs.join("::"), &u.tree);

            // Classify the whole `use` tree from the shared `path` prefix.
            // A bare `Leaf` (`use crate::config;` / `use crate::config::X;`)
            // and every endpoint of a braced group (`use crate::{a, b};`) go
            // through the same module-vs-symbol logic, so a group's local
            // modules are all folded in as deps — not lost to the symbol
            // path. The returned kind drives suppression of this one
            // declaration's byte range.
            let kind = classify_use_tree(&u.tree, &segs, &ctx, &mut deps, &mut aliases);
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
        parse_file_at_depth(&dep, root, cache, dep_names, read, depth + 1)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process;

    /// Throwaway `src/` tree under the OS temp dir; the caller removes it.
    /// The name carries the pid + tag so parallel tests don't collide.
    fn scratch_src(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("axle_graph_{}_{}", process::id(), tag))
            .join("src");
        fs::create_dir_all(&dir).expect("create scratch src");
        dir
    }

    #[test]
    fn test_parse_file_group_use_pushes_each_module_dep() {
        // `use crate::{a, b};` names two sibling module files. A `Group`
        // tree must discover BOTH as deps; the pre-fix code only unpacked a
        // top-level `Leaf`, so a group fell through to the symbol path and
        // neither module was ever pushed.
        let src = scratch_src("group_use");
        fs::write(src.join("a.axle"), "fn a_val() : i32 { return 1; }\n").unwrap();
        fs::write(src.join("b.axle"), "fn b_val() : i32 { return 2; }\n").unwrap();
        let main = src.join("main.axle");
        fs::write(
            &main,
            "use crate::{a, b};\nfn main() : i32 { return a_val() + b_val(); }\n",
        )
        .unwrap();

        let mut cache = HashMap::new();
        parse_file(&main, &src, &mut cache, &HashSet::new(), &disk_read).expect("parse_file ok");

        let info = cache.get(&canon(&main)).expect("main cached");
        assert!(
            info.deps.contains(&canon(&src.join("a.axle"))),
            "module `a` must be discovered as a dep"
        );
        assert!(
            info.deps.contains(&canon(&src.join("b.axle"))),
            "module `b` must be discovered as a dep"
        );
        // Both endpoints resolved locally → the whole group is one stripped
        // `Local` use.
        assert_eq!(info.uses.len(), 1);
        assert_eq!(info.uses[0].kind, UseKind::Local);

        let _ = fs::remove_dir_all(src.parent().unwrap());
    }

    #[test]
    fn test_parse_file_unresolved_group_use_kept_no_deps() {
        // A group whose members back no file resolves to nothing: no deps,
        // and the line is kept verbatim to surface as an ordinary sema error.
        let src = scratch_src("group_missing");
        let main = src.join("main.axle");
        fs::write(
            &main,
            "use crate::{gone, absent};\nfn main() : i32 { return 0; }\n",
        )
        .unwrap();

        let mut cache = HashMap::new();
        parse_file(&main, &src, &mut cache, &HashSet::new(), &disk_read).expect("parse_file ok");

        let info = cache.get(&canon(&main)).expect("main cached");
        assert!(info.deps.is_empty(), "no backing files → no deps");
        assert_eq!(info.uses.len(), 1);
        assert_eq!(info.uses[0].kind, UseKind::Kept);

        let _ = fs::remove_dir_all(src.parent().unwrap());
    }
}
