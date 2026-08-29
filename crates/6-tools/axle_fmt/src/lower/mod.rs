//! AST → [`Doc`] lowering.
//!
//! Each submodule owns one slice of the language taxonomy: [`decls`]
//! (top-level items + class members), [`stmts`] (statement forms),
//! [`exprs`] (expressions), [`types`] (type syntax). They share the
//! [`LowerCtx`] carrier (config + source + the comment cursor) and the
//! sequencing helpers below, which interleave recovered comments and
//! source-faithful blank lines between sibling nodes.
//!
//! Entry invariant: an [`axle_ast::Program`] parsed from `src`, plus a
//! freshly-scanned [`Trivia`]. Exit invariant: a [`Doc`] whose every
//! comment has been drained from the cursor exactly once.

pub mod aggregates;
pub mod decls;
pub mod exprs;
mod extern_block;
pub mod stmts;
pub mod types;

use std::collections::HashMap;

use crate::comments::{comment_doc, Comment, Trivia};
use crate::config::FmtConfig;
use crate::doc::{concat, group, if_break, indent, join, layout, text, Doc};
use axle_ast::{Block, Program, Span};

/// Largest width spread (longest minus shortest entry) within a run for which
/// columns are still aligned — used both for trailing comments and for field
/// `:` columns. Beyond it the padding on the short entries would be "abusive",
/// so each falls back to its natural width. Keeps `x = 1; // a` next to
/// `longCall(a, b); // b` from pushing the first comment 20 columns right.
pub(crate) const ALIGN_MAX_SPREAD: usize = 24;

/// What a sequence's entries are, which decides whether documentation above
/// an entry earns a blank line of its own.
///
/// A doc comment opens a documented *item*, so it is separated from the item
/// before it. Inside a block the same comment is a remark on the next
/// statement and stays exactly where the author put it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeqLevel {
    /// A top-level declaration, an aggregate member, or an enum variant.
    Item,
    /// A statement within a brace-delimited block.
    Statement,
}

/// Threaded lowering state: the resolved config, the verbatim source (for
/// blank-line gaps), and the source-ordered comment cursor.
pub struct LowerCtx<'a> {
    /// Fully-resolved formatter configuration.
    pub cfg: &'a FmtConfig,
    /// The verbatim source — only read to count blank lines between
    /// sibling nodes, never re-parsed.
    pub src: &'a str,
    /// The comment cursor, drained in source order as nodes are emitted.
    pub trivia: Trivia,
    /// Field-declaration `:`-alignment: maps a field's source start offset to
    /// the column its name part is padded to, so a run of sibling fields lines
    /// their `:` up. Empty unless an aggregate body populated it (see
    /// `aggregates::populate_field_align`); a field not present pads to its own
    /// width (a single space before `:`).
    pub field_align: HashMap<u32, usize>,
}

/// Lower a whole program to a document.
///
/// The renderer guarantees a single trailing newline, so the program body
/// needs no explicit terminator here.
pub fn lower_program(cx: &mut LowerCtx, program: &Program) -> Doc {
    // Grouped first: an `extern "<abi>" from "<lib>" { … }` block reaches
    // the AST desugared into one declaration per member, and the library
    // it named has no other spelling. See [`extern_block`].
    let items = extern_block::group(&program.declarations, cx.src);
    lower_seq(
        cx,
        &items,
        extern_block::TopItem::span,
        extern_block::top_item_doc,
        u32::MAX,
        SeqLevel::Item,
    )
}

/// Lower a brace-delimited block. An empty block with no interior
/// comments collapses to `{}`; otherwise the statements (and any
/// comments among them) are indented between hard-broken braces.
pub fn lower_block(cx: &mut LowerCtx, block: &Block) -> Doc {
    let inner = lower_seq(
        cx,
        &block.statements,
        |s| s.span,
        stmts::lower_stmt,
        block.span.end(),
        SeqLevel::Statement,
    );
    if let Doc::Concat(parts) = &inner {
        if parts.is_empty() {
            return text("{}");
        }
    }
    concat(vec![
        text("{"),
        indent(concat(vec![Doc::HardLine, inner])),
        Doc::HardLine,
        text("}"),
    ])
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
        let width = flat_width(&node, cx.cfg);
        let trailing = cx.trivia.take_trailing(cx.src, span_of(item).end());
        entries.push(SeqEntry {
            leading,
            node_blanks,
            documented,
            force_blank_before,
            node,
            width,
            trailing,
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
    let align = align_columns(&entries);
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
}

/// Per-entry target column for a trailing comment: the max node width across
/// the entry's *alignment run* — a maximal stretch of adjacent entries that
/// each carry a single-line node plus a trailing comment, unbroken by a
/// blank line, a leading comment, or a comment-less line. Runs shorter than
/// two lines, or whose width spread exceeds [`ALIGN_MAX_SPREAD`], collapse to
/// each line's own width (a single leading space before the comment).
fn align_columns(entries: &[SeqEntry]) -> Vec<usize> {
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
        if j - i >= 2 && max - min <= ALIGN_MAX_SPREAD {
            for col in out.iter_mut().take(j).skip(i) {
                *col = max;
            }
        }
        i = j;
    }
    out
}

/// The width of `doc` rendered flat on a single line, or `None` when it
/// breaks across lines (an unalignable trailing-comment host). Laid out in
/// isolation, so the count is the bare content width, independent of the
/// block indentation every sibling shares.
pub(crate) fn flat_width(doc: &Doc, cfg: &FmtConfig) -> Option<usize> {
    let rendered = layout(doc, cfg);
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

/// Count the blank lines immediately preceding byte offset `pos`, capped
/// at `max`. Walks back over the trailing run of whitespace and newlines
/// from the last non-blank byte: `n` newlines in that run means `n - 1`
/// blank lines. Anchoring on `pos` alone keeps the count correct across a
/// compound statement whose AST span under-covers its trailing block.
pub(crate) fn blank_lines_before(src: &str, pos: u32, max: usize) -> usize {
    let bytes = src.as_bytes();
    let mut i = (pos as usize).min(bytes.len());
    let mut newlines = 0usize;
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b'\n' => newlines += 1,
            b' ' | b'\t' | b'\r' => {}
            _ => break,
        }
    }
    newlines.saturating_sub(1).min(max)
}

/// Byte offset just past the `}` that closes the first `{` at or after
/// `start`, balancing nesting and ignoring braces inside `"…"` / `'…'`
/// literals and `//` / `/* … */` comments. `None` if no balanced `{ … }`
/// follows. Used to recover a declaration's full source extent when its AST
/// span covers only the leading keyword.
pub(crate) fn brace_balanced_end(src: &str, start: u32) -> Option<u32> {
    let b = src.as_bytes();
    let n = b.len();
    let mut i = start as usize;
    let mut depth: i32 = 0;
    let mut opened = false;
    while i < n {
        match b[i] {
            b'"' | b'\'' => {
                let q = b[i];
                i += 1;
                while i < n && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'/' if i + 1 < n && b[i + 1] == b'/' => {
                while i < n && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < n && b[i + 1] == b'*' => {
                i += 2;
                while i + 1 < n && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            b'{' => {
                depth += 1;
                opened = true;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
                if opened && depth == 0 {
                    return Some(i as u32);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Emit the source bytes `start..end` verbatim, split into hard-broken
/// lines so the [`Doc`] never carries an embedded newline. Used for surface
/// constructs the formatter does not yet reconstruct (a `trait` body's
/// `impl Self` table) — preserving them exactly rather than dropping them.
pub(crate) fn verbatim_lines(cx: &LowerCtx, start: u32, end: u32) -> Doc {
    let slice = match cx.src.get(start as usize..end as usize) {
        Some(s) => s,
        None => return Doc::Nil,
    };
    let mut parts: Vec<Doc> = Vec::new();
    for (i, line) in slice.split('\n').enumerate() {
        if i > 0 {
            parts.push(Doc::HardLine);
        }
        parts.push(text(line.trim_end().to_string()));
    }
    concat(parts)
}

/// A comma-separated list inside `open`/`close` delimiters that lays out
/// flat (`(a, b)`) or one-per-line when it overflows. No trailing comma:
/// the surface grammar rejects one in a call-argument / parameter / tuple
/// list, so this form stays universally valid.
pub fn punctuated(_cx: &LowerCtx, items: Vec<Doc>, open: &str, close: &str) -> Doc {
    punctuated_inner(items, open, close, false)
}

/// Like [`punctuated`], but emits a trailing comma on the broken form
/// when [`FmtConfig::trailing_comma`] is set. Used only where the grammar
/// accepts one — brace-delimited array and struct-literal lists.
pub fn punctuated_with_trailing(cx: &LowerCtx, items: Vec<Doc>, open: &str, close: &str) -> Doc {
    punctuated_inner(items, open, close, cx.cfg.trailing_comma)
}

/// Shared body of the two punctuated forms.
fn punctuated_inner(items: Vec<Doc>, open: &str, close: &str, trailing: bool) -> Doc {
    if items.is_empty() {
        return text(format!("{}{}", open, close));
    }
    let body = join(items, concat(vec![text(","), Doc::Line]));
    let tail = if trailing {
        if_break(text(","), Doc::Nil)
    } else {
        Doc::Nil
    };
    group(concat(vec![
        text(open),
        indent(concat(vec![Doc::SoftLine, body, tail])),
        Doc::SoftLine,
        text(close),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::layout;

    fn fmt(src: &str) -> String {
        let cfg = FmtConfig::default();
        let tokens = axle_lexer::tokenize(src).expect("lex");
        let program = axle_parser::parse(tokens).expect("parse");
        let mut cx = LowerCtx {
            cfg: &cfg,
            src,
            trivia: Trivia::scan(src),
            field_align: HashMap::new(),
        };
        layout(&lower_program(&mut cx, &program), &cfg)
    }

    #[test]
    fn test_empty_block_collapses_to_braces() {
        assert_eq!(fmt("fn f() : void {}\n"), "fn f() : void {}\n");
    }

    #[test]
    fn test_blank_lines_capped_at_max() {
        // Three blank lines between items collapse to the default cap of 1.
        let out = fmt("fn a() : void {}\n\n\n\nfn b() : void {}\n");
        assert_eq!(out, "fn a() : void {}\n\nfn b() : void {}\n");
    }
}
