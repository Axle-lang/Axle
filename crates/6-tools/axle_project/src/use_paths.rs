//! `use` paths into files — the classifier behind the import graph.
//!
//! One question, asked once per endpoint of every `use` declaration:
//! does this path name a module of this crate, a declared dependency, or
//! something to leave alone? The answer decides three things at once —
//! which file the walk recurses into, which alias the merge strips, and
//! whether the declaration survives into the translation unit.
//!
//! It is a module of its own because it is a different job from
//! [`graph`](crate::graph)'s: that one walks and caches, this one
//! resolves. The two meet at [`classify_use_tree`], which is the only
//! entry point `graph` calls.
//!
//! A module whose implementation depends on the OS resolves through
//! [`ports::resolve`](crate::ports), so a portable file's imports never name
//! a platform; the two ways that can go wrong are collected as data on
//! [`UseScan`] rather than returned, because the walk classifies every
//! endpoint before its caller decides.
//!
//! Entry/exit: pure over the filesystem (`is_file` probes only);
//! failures surface as [`PortResolveError`] data, never printed here.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use axle_ast::DeclarationKind;

use crate::graph::{canon, UseKind, UseSite};
use crate::ports::resolve::{self, PortResolveError};
use crate::ports::ActivePorts;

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

/// The immutable resolution environment threaded through a `use` tree
/// walk: the importing file's own directory (for relative imports), the
/// package source root (for `crate`-rooted imports), and the set of
/// declared cross-crate dependency names.
pub(crate) struct UseResolveCtx<'a> {
    dir: &'a Path,
    root: &'a Path,
    dep_names: &'a HashSet<String>,
    /// The crate's ports, with the one this build compiles already
    /// chosen — which files of a module tree join this unit.
    ports: &'a ActivePorts,
}

/// What one file's `use` tree walk collects.
///
/// The three grew together and travel together through the walk, so they
/// are one parameter rather than three: `deps` is what the recursion
/// follows, `aliases` is what the merge strips, and `issues` is what
/// stops the build (CONV-014).
#[derive(Default)]
pub(crate) struct UseScan {
    /// Local modules this file imports, as resolved paths.
    pub(crate) deps: Vec<PathBuf>,
    /// Module aliases bound by a module import.
    pub(crate) aliases: Vec<String>,
    /// Path conflicts met while resolving — an empty vector is the
    /// only shape that produces a compilation unit.
    pub(crate) issues: Vec<PortResolveError>,
    /// Module paths this file reached **through a port** — the seams, as
    /// `(parent directory, stem)`.
    ///
    /// Collected here rather than derived later because this is the only
    /// place that knows both halves of the definition: a seam is a path
    /// resolved into a port directory *from a file that is not itself in
    /// one*. A port's private helper fails the second half, which is what
    /// keeps it out of the completeness check that no other port owes one.
    pub(crate) seams: BTreeSet<(PathBuf, String)>,
}

/// The file `segs` names under the active port, recording a conflict
/// rather than returning it: the walk classifies every endpoint before
/// the caller decides, so an error here is data the file carries out and
/// not a control-flow break in the middle of a `use` tree.
///
/// `None` is also a `std::…` path and any path naming no local module.
fn resolve_or_record(
    ctx: &UseResolveCtx<'_>,
    segs: &[&str],
    scan: &mut UseScan,
) -> Option<PathBuf> {
    let base = module_dir_for(ctx.dir, ctx.root, segs)?;
    match resolve::module_file(&base, ctx.ports) {
        Ok(found) => {
            if let Some(file) = found.as_ref() {
                note_seam(ctx, &base, file, scan);
            }
            found
        }
        Err(issue) => {
            scan.issues.push(issue);
            None
        }
    }
}

/// Record a resolution that went through a port, when the importing
/// file is not itself inside one.
///
/// The comparison is on the *parent*: a portable answer sits beside the
/// path's own directory, and a port's answer sits one level in. That is
/// the whole test, and it needs nothing the resolver did not already
/// compute.
fn note_seam(ctx: &UseResolveCtx<'_>, base: &Path, file: &Path, scan: &mut UseScan) {
    if ctx.ports.is_empty() || ctx.ports.inside_a_port(ctx.dir) {
        return;
    }
    let (Some(parent), Some(stem)) = (base.parent(), base.file_name()) else {
        return;
    };
    if file.parent() == Some(parent) {
        return;
    }
    scan.seams
        .insert((parent.to_path_buf(), stem.to_string_lossy().into_owned()));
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
    scan: &mut UseScan,
) -> UseKind {
    let mut full = prefix.to_vec();
    full.push(name);
    // A resolution that conflicts is recorded and treated as unresolved
    // for the rest of this classification: the build fails on the issue,
    // and until it does, guessing which file was meant would put an
    // arbitrary one in the unit.
    if let Some(mf) = resolve_or_record(ctx, &full, scan) {
        scan.deps.push(canon(&mf));
        scan.aliases
            .push(alias.clone().unwrap_or_else(|| name.to_string()));
        return UseKind::Local;
    }
    if let Some(mf) = resolve_or_record(ctx, prefix, scan) {
        scan.deps.push(canon(&mf));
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
    scan: &mut UseScan,
) -> UseKind {
    use axle_ast::declaration::{UseItem, UseTree};
    match tree {
        UseTree::Leaf { name, alias, .. } => classify_leaf(name, alias, prefix, ctx, scan),
        UseTree::Group(items) => {
            let kinds: Vec<UseKind> = items
                .iter()
                .map(|item| match item {
                    UseItem::Leaf { name, alias, .. } => {
                        classify_leaf(name, alias, prefix, ctx, scan)
                    }
                    UseItem::Nested { segment, tree } => {
                        let mut nested = prefix.to_vec();
                        nested.push(segment.name.as_str());
                        classify_use_tree(tree, &nested, ctx, scan)
                    }
                })
                .collect();
            reduce_group_kind(&kinds)
        }
    }
}

/// Classify every `use` declaration in `program`.
///
/// The one entry point [`graph`](crate::graph) calls: it hands over a
/// parsed file and gets back the sites the merge suppresses and
/// everything the walk needs to continue — which is why the resolution
/// context below never leaves this module.
pub(crate) fn scan_uses(
    program: &axle_ast::Program,
    dir: &Path,
    root: &Path,
    dep_names: &HashSet<String>,
    ports: &ActivePorts,
) -> (Vec<UseSite>, UseScan) {
    let mut uses = Vec::new();
    let mut scan = UseScan::default();
    let ctx = UseResolveCtx {
        dir,
        root,
        dep_names,
        ports,
    };
    for decl in &program.declarations {
        if let DeclarationKind::Use(u) = &decl.kind {
            let segs: Vec<&str> = u.path.iter().map(|s| s.name.as_str()).collect();
            // From the declaration's first token, not from `use`: the
            // `use` node's span opens at the keyword, so a leading `pub`
            // or an annotation would survive the suppression and bind to
            // whatever declaration follows — a `pub use` silently
            // exporting the next function. The end stays the `use`
            // node's, since a `Declaration`'s span is its first token
            // rather than a range over the whole item.
            let start = decl.span.start() as usize;
            let end = u.span.end() as usize;
            let sig = crate::use_sig::canonical_use_sig(&segs.join("::"), &u.tree);

            // Classify the whole `use` tree from the shared `path` prefix.
            // A bare `Leaf` (`use crate::config;` / `use crate::config::X;`)
            // and every endpoint of a braced group (`use crate::{a, b};`) go
            // through the same module-vs-symbol logic, so a group's local
            // modules are all folded in as deps — not lost to the symbol
            // path. The returned kind drives suppression of this one
            // declaration's byte range.
            let kind = classify_use_tree(&u.tree, &segs, &ctx, &mut scan);
            uses.push(UseSite {
                start,
                end,
                kind,
                sig,
            });
        }
    }
    (uses, scan)
}
