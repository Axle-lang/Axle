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

use super::{blank_lines_before, LowerCtx, SeqLevel, ALIGN_MAX_SPREAD};
use crate::comments::{comment_doc, Comment};
use crate::config::FmtConfig;
use crate::doc::{concat, layout, text, Doc};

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
    lower_seq_spaced(cx, items, span_of, lower_one, end_pos, |_, _| false, level)
}

/// [`lower_seq`] with an extra rule: when `force_blank_between(prev, cur)`
/// holds for two adjacent items, a blank line is guaranteed before `cur`
/// even if the author wrote none (a class separates its field block from
/// its methods this way). The forced blank still honours `max_blank_lines`,
/// so a project that bans blank lines is left untouched.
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
    force_blank_between: impl Fn(&T, &T) -> bool,
    level: SeqLevel,
) -> Doc {
    let max_blank = cx.cfg.max_blank_lines;
    // What a line of this sequence actually has: the page less the block's
    // own indentation, which every sibling shares.
    let avail = cx.cfg.max_line_width.saturating_sub(cx.indent_cols);

    // Phase 1 — lower every item in order, capturing its leading comments,
    // the node document, the node's flat width (for trailing-comment
    // alignment), and any trailing comment on the node's own line. Done in a
    // first pass so phase 2 can align a whole run of trailing comments to a
    // shared column before any of them is committed to the output.
    let mut entries: Vec<SeqEntry> = Vec::new();
    for (k, item) in items.iter().enumerate() {
        let node_start = span_of(item).start();
        let mut leading = Vec::new();
        let mut documented = false;
        for c in cx.trivia.take_before(node_start) {
            documented |= level == SeqLevel::Item && c.is_doc();
            leading.push((
                blank_lines_before(cx.src, c.start, max_blank),
                comment_doc(&c),
            ));
        }
        let node_blanks = blank_lines_before(cx.src, node_start, max_blank);
        let force_blank_before = k > 0 && force_blank_between(&items[k - 1], item);
        let node = lower_one(cx, item);
        let width = flat_width(&node, cx.cfg, avail);
        let trailing = cx.trivia.take_trailing(cx.src, span_of(item).end());
        let comment_width = trailing
            .as_ref()
            .and_then(|c| flat_width(&comment_doc(c), cx.cfg, avail));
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
        .map(|c| {
            (
                blank_lines_before(cx.src, c.start, max_blank),
                comment_doc(c),
            )
        })
        .collect();

    // Phase 2 — per-entry alignment column for trailing comments, then emit.
    let align = align_columns(&entries, avail);
    let mut parts: Vec<Doc> = Vec::new();
    let mut first = true;
    for (i, e) in entries.iter().enumerate() {
        // A forced separation — a field/method boundary, or an item opened
        // by documentation — applies to whichever separator comes first in
        // the entry: the first leading comment if any, else the node itself.
        // The blank therefore lands above the comment block, never between a
        // comment and the node it belongs to.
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
            node_doc = concat(vec![node_doc, text(" ".repeat(pad)), comment_doc(c)]);
        }
        parts.push(node_doc);
    }
    for (blanks, doc) in tail {
        push_sep(&mut parts, &mut first, blanks);
        parts.push(doc);
    }

    concat(parts)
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
/// two lines, or whose width spread exceeds [`ALIGN_MAX_SPREAD`], collapse to
/// each line's own width (a single leading space before the comment).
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
        // entries[i..j] is one run; align its comments unless it is a lone
        // line or too ragged to align without abusive padding.
        let widths = entries[i..j].iter().filter_map(|e| e.width);
        let max = widths.clone().max().unwrap_or(0);
        let min = widths.min().unwrap_or(0);
        let widest_comment = entries[i..j]
            .iter()
            .map(|e| e.comment_width.unwrap_or(0))
            .max()
            .unwrap_or(0);
        // A column that pushes a comment past the page is not an alignment:
        // the padding is measured before the node is rendered, so a line that
        // overflows with it breaks the node the padding was measured against,
        // and the comment lands at a column no run agrees on. The next run of
        // the formatter then reads a multi-line node and puts the comment back
        // one space away — the output was never a fixed point.
        let column_fits = max + 1 + widest_comment <= avail;
        if j - i >= 2 && max - min <= ALIGN_MAX_SPREAD && column_fits {
            for col in out.iter_mut().take(j).skip(i) {
                *col = max;
            }
        }
        i = j;
    }
    out
}

/// The width of `doc` rendered on a single line within `avail` columns, or
/// `None` when it breaks across lines (an unalignable trailing-comment host).
///
/// `avail` is what the caller actually has: the configured width less the
/// indentation the node sits at. Measured against the full width instead, a
/// statement that fits only because the measurement forgot its indentation
/// is called single-line, its trailing comment is padded to a column the
/// broken node never reaches, and the next run of the formatter moves it —
/// so the output is not a fixed point, which is the property `--check` rests
/// on.
pub(crate) fn flat_width(doc: &Doc, cfg: &FmtConfig, avail: usize) -> Option<usize> {
    let narrowed = FmtConfig {
        max_line_width: avail,
        ..cfg.clone()
    };
    let rendered = layout(doc, &narrowed);
    let line = rendered.trim_end_matches('\n');
    if line.contains('\n') {
        None
    } else {
        Some(line.chars().count())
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
