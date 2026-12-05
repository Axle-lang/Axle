//! `use`-line ordering — the layers a project's imports read in.
//!
//! A `use` block is a map of what a file reaches for, and it reads fastest
//! grouped by how far the reach goes: the standard library first, then the
//! external packages, then the project's own crates, then the file's own
//! crate. This module sorts each contiguous run of `use` declarations into
//! that order — lexicographically within a layer — and reports the runs it
//! ordered, so the sequencer separates their layers with a blank line.
//!
//! A run the author's comments touch is left alone, order and spacing both:
//! reordering would move the remarks to statements they were not written
//! about, and a formatter that relocates a comment to the wrong side of a
//! rewrite reads as damage. The sort is on the item list before it is
//! lowered, so the sequencer still owns every separator it emits.

use axle_ast::declaration::{UseDecl, UseItem, UseTree};

use crate::comments::leading_block_start;
use crate::config::{UseLayers, UseSort};
use crate::files::source::line_end_after;
use crate::lower::decls::extern_block::TopItem;
use crate::lower::{LowerCtx, Separation};

/// The runs of `use` declarations the sort actually reordered.
///
/// This set owns the boundary question: a layer boundary is forced inside a
/// run the sort ordered, and nowhere else — a run the author's comments kept
/// in source order keeps the author's spacing too, so a formatter that left
/// the order alone cannot impose blanks it was told not to.
#[derive(Debug, Default)]
pub(crate) struct SortedRuns {
    /// The spans the ordered runs cover.
    runs: Vec<SortedRun>,
}

/// One ordered run, as the source span it covers.
#[derive(Debug, Clone, Copy)]
struct SortedRun {
    /// First byte of the run's first declaration.
    start: u32,
    /// First byte past the run's last declaration.
    end: u32,
}

impl SortedRuns {
    /// The run the sort ordered that the item beginning at `pos` belongs to.
    fn run_containing(&self, pos: u32) -> Option<SortedRun> {
        self.runs
            .iter()
            .find(|r| pos >= r.start && pos < r.end)
            .copied()
    }

    /// What the sequencer puts between two adjacent items of a run this pass
    /// ordered.
    ///
    /// A new layer opens with a blank line, so each layer reads as one
    /// block; inside a layer the run is glued, because the author's blank
    /// lines there belonged to an order the sort discarded — carried along,
    /// one would land between two imports that were never adjacent. A pair
    /// the sort did not touch (the sort is off, or the run's comments kept
    /// it) keeps the author's spacing.
    pub(crate) fn separation(
        &self,
        prev: &TopItem,
        cur: &TopItem,
        layers: &UseLayers,
    ) -> Separation {
        match (
            self.run_containing(prev.span().start()),
            self.run_containing(cur.span().start()),
        ) {
            (Some(_), Some(_)) => {}
            // The first item of a run follows whatever the run's first source
            // line followed, which is not where the sort put this item.
            (None, Some(run)) => return Separation::AuthorAt(run.start),
            (Some(_), None) | (None, None) => return Separation::Author,
        }
        let (Some(p), Some(c)) = (prev.use_decl(), cur.use_decl()) else {
            return Separation::Author;
        };
        if UseLayer::of(&use_root(p), layers) != UseLayer::of(&use_root(c), layers) {
            Separation::ForceBlank
        } else {
            Separation::Glue
        }
    }

    /// Record a run that was reordered, by the source span it covers.
    fn record(&mut self, start: u32, end: u32) {
        self.runs.push(SortedRun { start, end });
    }
}

impl SortedRuns {
    /// Sort every comment-free run of `use` declarations, in place, by layer
    /// then lexicographically, and report the runs it ordered. A run shorter
    /// than two has nothing to order.
    pub(crate) fn from_sorting(items: &mut [TopItem], cx: &LowerCtx) -> Self {
        let mut sorted = Self::default();
        if cx.cfg.use_sort == UseSort::None {
            return sorted;
        }
        let mut i = 0;
        while i < items.len() {
            if items[i].use_decl().is_none() {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < items.len() && items[j].use_decl().is_some() {
                j += 1;
            }
            // The guarded range opens on the block of comments standing
            // directly above the run — a file header separated by a blank line
            // is not the run's, so it does not stop the sort. Without the
            // bound, a standing comment just above the first `use` would be
            // handed to whichever declaration the sort moved to the top.
            let leading_start = match i {
                0 => Some(leading_block_start(cx.src, items[i].span().start())),
                _ => line_end_after(cx.src, items[i - 1].span().end()),
            };
            // A run whose guarded range cannot be placed stays in author order.
            let Some(leading_start) = leading_start else {
                i = j;
                continue;
            };
            let fenced = items[i..j]
                .iter()
                .any(|it| cx.trivia.is_fmt_off(it.span().start()));
            if j - i >= 2 && !fenced && run_is_comment_free(cx, &items[i..j], leading_start) {
                let layers = &cx.cfg.use_layers;
                let (run_start, run_end) = (items[i].span().start(), items[j - 1].span().end());
                // Inside a run every item is a `use`, so the key is always
                // present; `None` only exists to keep the key total.
                items[i..j].sort_by_key(|it| it.use_decl().map(|u| use_key(u, layers)));
                sorted.record(run_start, run_end);
            }
            i = j;
        }
        sorted
    }
}

/// Whether a run of items carries no comment inside it, ahead of it, or
/// trailing its last line — the only runs that may be reordered. `start` is
/// where the run's leading block begins (the previous item's next line, or
/// the file's first byte), and the check reaches to the end of the last
/// item's line, because a comment there is a trailing one and would follow
/// whichever item the sort put last.
fn run_is_comment_free(cx: &LowerCtx, run: &[TopItem], start: u32) -> bool {
    let last_end = run[run.len() - 1].span().end();
    match line_end_after(cx.src, last_end) {
        Some(end) => !cx.trivia.has_comment_between(start, end),
        None => false,
    }
}

/// The layer a `use` root names, in the order the layers read. Ordered so
/// the sort key compares them without a numeric scale that would have to be
/// kept in step with this list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum UseLayer {
    /// The standard library / runtime.
    Stdlib,
    /// Anything the layer table does not name.
    External,
    /// Another crate of this project.
    Workspace,
    /// The crate the file belongs to.
    Own,
}

impl UseLayer {
    /// Which layer a root names.
    fn of(root: &str, layers: &UseLayers) -> Self {
        if layers.stdlib_roots.iter().any(|r| r == root) {
            UseLayer::Stdlib
        } else if layers.own_crate_roots.iter().any(|r| r == root) {
            UseLayer::Own
        } else if layers.workspace_deps.iter().any(|r| r == root) {
            UseLayer::Workspace
        } else {
            UseLayer::External
        }
    }
}

/// The sort key: the layer the path's root names, then the path's
/// segments, then what the path reaches — lexicographic, so a shorter prefix
/// sorts before its extensions, a crate's imports read as one tree, and two
/// imports that differ only in the symbol they name still have an order.
fn use_key(u: &UseDecl, layers: &UseLayers) -> (UseLayer, Vec<String>, String) {
    let segments: Vec<String> = u.path.iter().map(|s| s.name.clone()).collect();
    (
        UseLayer::of(&use_root(u), layers),
        segments,
        tree_key(&u.tree),
    )
}

/// What a `use` tree names, as one string a sort can compare.
fn tree_key(tree: &UseTree) -> String {
    match tree {
        UseTree::Leaf { name, alias, .. } => {
            format!("{name} as {}", alias.as_deref().unwrap_or(""))
        }
        UseTree::Group(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(|item| match item {
                    UseItem::Leaf { name, alias, .. } => {
                        format!("{name} as {}", alias.as_deref().unwrap_or(""))
                    }
                    UseItem::Nested { segment, tree } => {
                        format!("{}::{}", segment.name, tree_key(tree))
                    }
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

/// The first path segment a `use` spells — the name the layer question is
/// asked of. A prefix-less `use` sorts by its leaf.
fn use_root(u: &UseDecl) -> String {
    u.path
        .first()
        .map(|s| s.name.clone())
        .unwrap_or_else(|| match &u.tree {
            UseTree::Leaf { name, .. } => name.clone(),
            UseTree::Group(_) => String::new(),
        })
}
