//! A run of sibling nodes, and what sits between them.
//!
//! A program's declarations, a block's statements and an aggregate's members
//! are the same shape: nodes in source order, with the author's comments and
//! blank lines interleaved. This module emits that run — draining the comment
//! cursor in order, preserving up to `max_blank_lines` of the spacing, and
//! aligning a run of trailing comments to a shared column.
//!
//! Entry: the lowering context, the items, and how to lower one. Exit: a
//! `Doc` for the whole run, with every comment that began before `end_pos`
//! drained from the cursor.
//!
//! The alignment is the only decision here taken *before* the renderer runs,
//! which is why it is bounded twice: a node is measured against the width its
//! own indentation leaves, and a column that would push a comment past the
//! page is refused. Either bound missing, the padding breaks the node it was
//! measured against and the next run of the formatter moves the comment back.

use axle_ast::Span;

use crate::comments::Comment;
use crate::config::FmtConfig;
use crate::doc::Doc;
use crate::files::source::{blank_lines_before, line_start};
use crate::lower::{run_column, LowerCtx, SeqLevel};

/// What the sequencer puts between two adjacent items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Separation {
    /// Whatever the author wrote, capped by `max_blank_lines`.
    Author,
    /// The author's spacing, measured at this source offset instead of at the
    /// node: an item a rule moved carries the gap that belonged to the place it
    /// now fills.
    AuthorAt(u32),
    /// At least one blank line, still capped — a boundary the layout owns
    /// (a class between its fields and its methods, two `use` layers).
    ForceBlank,
    /// No blank at all — a run whose order a rule replaced, so the blank
    /// lines the author wrote between its items say nothing about this order.
    Glue,
}

/// Emit a sequence of sibling nodes with their interleaved comments and
/// blank lines, draining every comment that begins before `end_pos`.
///
/// The per-node separator preserves up to `max_blank_lines` of the user's
/// original spacing so deliberate grouping survives a reformat; the first
/// node never carries a leading separator.
pub(crate) fn lower_seq<T>(
    cx: &mut LowerCtx,
    items: &[T],
    span_of: impl Fn(&T) -> Span,
    lower_one: impl Fn(&mut LowerCtx, &T) -> Doc,
    end_pos: u32,
    level: SeqLevel,
) -> Doc {
    lower_seq_spaced(
        cx,
        items,
        span_of,
        lower_one,
        end_pos,
        |_, _| Separation::Author,
        level,
    )
}

/// [`lower_seq`] with an extra rule: what `separate_between(prev, cur)`
/// answers decides the gap before `cur`. `ForceBlank` guarantees a blank
/// line even if the author wrote none (a class separates its field block
/// from its methods this way); `Glue` suppresses any blank; `Author` keeps
/// the source. A forced blank still honours `max_blank_lines`, so a project
/// that bans blank lines is left untouched.
///
/// A [`SeqLevel::Item`] entry carrying documentation is forced apart the
/// same way, so a doc comment always opens a visually separate item instead
/// of gluing onto the run of members above it.
pub(crate) fn lower_seq_spaced<T>(
    cx: &mut LowerCtx,
    items: &[T],
    span_of: impl Fn(&T) -> Span,
    lower_one: impl Fn(&mut LowerCtx, &T) -> Doc,
    end_pos: u32,
    separate_between: impl Fn(&T, &T) -> Separation,
    level: SeqLevel,
) -> Doc {
    let max_blank = cx.cfg.max_blank_lines;
    // What a line of this sequence actually has: the page less the block's
    // own indentation, which every sibling shares.
    let avail = cx.cfg.max_line_width.saturating_sub(cx.indent_cols);

    // Phase 1 — lower every item in order, capturing its leading comments,
    // the node document, its flat width (for trailing-comment alignment), and
    // any trailing comment on its own line, so phase 2 can align a whole run
    // of trailing comments to a shared column before committing any.
    let mut entries: Vec<SeqEntry> = Vec::new();
    for (k, item) in items.iter().enumerate() {
        let node_start = span_of(item).start();
        let mut leading = Vec::new();
        let mut documented = false;
        let mut comment_break = false;
        for c in cx.trivia.take_before(node_start) {
            documented |= level == SeqLevel::Item && c.is_doc();
            comment_break = c.blank_after;
            leading.push((blank_lines_before(cx.src, c.start, max_blank), c.to_doc()));
        }
        let separation = if k == 0 {
            Separation::Author
        } else {
            separate_between(&items[k - 1], item)
        };
        let node_blanks = match separation {
            Separation::Glue => 0,
            Separation::Author | Separation::ForceBlank => {
                gap_before_node(cx, node_start, comment_break, max_blank)
            }
            Separation::AuthorAt(anchor) => gap_before_node(cx, anchor, comment_break, max_blank),
        };
        let force_blank_before = separation == Separation::ForceBlank;
        let node = lower_one(cx, item);
        let width = node.flat_width(cx.cfg, avail);
        let next_start = items
            .get(k + 1)
            .map_or(end_pos, |next| span_of(next).start());
        let trailing = cx
            .trivia
            .take_trailing(cx.src, span_of(item).end(), next_start);
        let comment_width = trailing
            .as_ref()
            .and_then(|c| c.to_doc().flat_width(cx.cfg, avail));
        entries.push(SeqEntry {
            leading,
            node_blanks,
            documented,
            force_blank_before,
            node,
            width,
            trailing,
            comment_width,
        });
    }
    let tail: Vec<(usize, Doc)> = cx
        .trivia
        .take_before(end_pos)
        .iter()
        .map(|c| (blank_lines_before(cx.src, c.start, max_blank), c.to_doc()))
        .collect();

    // Phase 2 — per-entry alignment column for trailing comments, then emit.
    let align = align_columns(&entries, avail);
    let mut parts: Vec<Doc> = Vec::new();
    let mut first = true;
    for (i, e) in entries.iter().enumerate() {
        // A forced separation — a field/method boundary, or an item opened by
        // documentation — applies to whichever separator comes first: the
        // first leading comment if any, else the node. The blank lands above
        // the comment block, never between a comment and its node.
        let mut forced = e.force_blank_before || e.documented;
        let bump = |blanks: usize, forced: &mut bool| -> usize {
            if *forced {
                *forced = false;
                blanks.max(1).min(max_blank)
            } else {
                blanks
            }
        };
        for (blanks, doc) in &e.leading {
            let b = bump(*blanks, &mut forced);
            push_sep(&mut parts, &mut first, b);
            parts.push(doc.clone());
        }
        let nb = bump(e.node_blanks, &mut forced);
        push_sep(&mut parts, &mut first, nb);
        let mut node_doc = e.node.clone();
        if let Some(c) = &e.trailing {
            // Pad to the run's shared column (one space minimum) so a block
            // of `… // note` lines line their comments up. A multi-line node
            // (`width == None`) never aligns, so it falls back to one space.
            let own = e.width.unwrap_or(align[i]);
            let pad = align[i].saturating_sub(own).saturating_add(1);
            node_doc = Doc::concat(vec![node_doc, Doc::text(" ".repeat(pad)), c.to_doc()]);
        }
        parts.push(node_doc);
    }
    for (blanks, doc) in tail {
        push_sep(&mut parts, &mut first, blanks);
        parts.push(doc);
    }

    Doc::concat(parts)
}

/// The blank lines between a node and whatever precedes it.
///
/// Measured from the node's *line*, not its first byte: a span may open
/// mid-line (`pub(file) instances`), and walking back from the token would
/// stop on `pub` and read the field as glued. Never fewer than the blank the
/// author left under the last leading comment — a reordered run must keep
/// that separation even when the node that now follows was written glued.
fn gap_before_node(cx: &LowerCtx, node_start: u32, comment_break: bool, max: usize) -> usize {
    let line = line_start(cx.src, node_start).unwrap_or(node_start);
    let from_line = blank_lines_before(cx.src, line, max);
    from_line.max(usize::from(comment_break)).min(max)
}

/// One lowered sibling node plus the comments bound to it, retained so a run
/// of trailing comments can be aligned before emission.
struct SeqEntry {
    /// Leading / standalone comments above the node, each with the blank
    /// lines that precede it.
    leading: Vec<(usize, Doc)>,
    /// Blank lines between the previous unit and this node.
    node_blanks: usize,
    /// The entry is an item whose leading comments document it, so it opens
    /// a new documented unit and is separated from the entry above.
    documented: bool,
    /// Force at least one blank line before this entry (a class field/method
    /// boundary) regardless of what the author wrote.
    force_blank_before: bool,
    /// The node's own document.
    node: Doc,
    /// Flat render width of `node`, or `None` when it spans several lines
    /// (those never join a trailing-comment alignment run).
    width: Option<usize>,
    /// A comment on the node's own line, if any.
    trailing: Option<Comment>,
    /// Flat render width of that comment, or `None` when it has none or
    /// spans several lines.
    comment_width: Option<usize>,
}

/// Per-entry target column for a trailing comment: the max node width across
/// the entry's *alignment run* — a maximal stretch of adjacent entries that
/// each carry a single-line node plus a trailing comment, unbroken by a
/// blank line, a leading comment, or a comment-less line. Runs shorter than
/// two lines, or whose width spread exceeds `MAX_SPREAD` (`lower/layout/align.rs`),
/// collapse to each line's own width (a single leading space before the
/// comment).
fn align_columns(entries: &[SeqEntry], avail: usize) -> Vec<usize> {
    let mut out: Vec<usize> = entries.iter().map(|e| e.width.unwrap_or(0)).collect();
    let alignable = |e: &SeqEntry, at_run_start: bool| {
        e.trailing.is_some()
            && e.width.is_some()
            && (at_run_start || (e.node_blanks == 0 && e.leading.is_empty()))
    };

    let mut i = 0;
    while i < entries.len() {
        if !alignable(&entries[i], true) {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < entries.len() && alignable(&entries[j], false) {
            j += 1;
        }
        // entries[i..j] is one run; align its comments unless the run is a
        // lone line, too ragged, or the shared column would push a comment
        // past the page — the padding is measured before the node is
        // rendered, so an overflowing line breaks the node it was measured
        // against and the comment lands at a column no run agrees on; the
        // output was never a fixed point.
        let widths: Vec<usize> = entries[i..j].iter().filter_map(|e| e.width).collect();
        let widest_comment = entries[i..j]
            .iter()
            .map(|e| e.comment_width.unwrap_or(0))
            .max()
            .unwrap_or(0);
        if let Some(col) = run_column(&widths) {
            if col + 1 + widest_comment <= avail {
                for c in out.iter_mut().take(j).skip(i) {
                    *c = col;
                }
            }
        }
        i = j;
    }
    out
}

impl Doc {
    /// The width of this document rendered on a single line within `avail`
    /// columns, or `None` when it breaks across lines (an unalignable
    /// trailing-comment host).
    ///
    /// `avail` is what the caller actually has: the configured width less the
    /// indentation the node sits at. Measured against the full width instead,
    /// a statement that fits only because the measurement forgot its
    /// indentation is called single-line, its trailing comment is padded to a
    /// column the broken node never reaches, and the next run of the formatter
    /// moves it — so the output is not a fixed point, which is the property
    /// `--check` rests on.
    pub(crate) fn flat_width(&self, cfg: &FmtConfig, avail: usize) -> Option<usize> {
        let narrowed = FmtConfig {
            max_line_width: avail,
            ..cfg.clone()
        };
        let rendered = self.render(&narrowed);
        let line = rendered.trim_end_matches('\n');
        if line.contains('\n') {
            None
        } else {
            Some(line.chars().count())
        }
    }
}

/// Push the separator before a unit: nothing before the first, otherwise
/// one hard break plus `blanks` extra blank lines.
fn push_sep(parts: &mut Vec<Doc>, first: &mut bool, blanks: usize) {
    if *first {
        *first = false;
        return;
    }
    parts.push(Doc::HardLine);
    for _ in 0..blanks {
        parts.push(Doc::HardLine);
    }
}
