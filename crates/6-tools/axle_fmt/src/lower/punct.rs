//! Delimited lists — `(a, b, c)` and its brace-shaped siblings.
//!
//! One responsibility: turn already-lowered item documents into a list
//! that lays out flat when it fits and stacked when it does not, or
//! stays stacked because the author wrote it that way.
//!
//! Entry/exit: pure over `Doc`; reads the source only to answer whether
//! a break was the author's.

use crate::doc::{concat, group, if_break, indent, join, text, Doc};

/// A comma-separated list inside `open`/`close` delimiters that lays out
/// flat (`(a, b)`) or one-per-line when it overflows. No trailing comma:
/// the surface grammar rejects one in a call-argument / parameter / tuple
/// list, so this form stays universally valid.
pub fn punctuated(items: Vec<Doc>, open: &str, close: &str) -> Doc {
    punctuated_inner(items, open, close, ",", false, BreakKind::Soft)
}

/// Like [`punctuated`], but kept broken when the author wrote it broken.
///
/// Fitting on one line is not the only thing a list can be judged on: a
/// call whose arguments are three parallel expressions reads as a table
/// when they are stacked and as a wall when they are not, and only the
/// author knows which it is. So a list whose opening delimiter is
/// followed by a newline in the source stays broken, and every other
/// list is laid out by width as before.
pub fn punctuated_kept(items: Vec<Doc>, open: &str, close: &str, layout: Layout) -> Doc {
    if layout == Layout::ByWidth {
        return punctuated_inner(items, open, close, ",", false, BreakKind::Soft);
    }
    kept_inner(items, open, close, false)
}

/// How a list is laid out: by what fits, or by what its author wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Flat if it fits, broken if it does not.
    ByWidth,
    /// Broken, because the author broke it.
    AsAuthored,
}

/// [`Layout::AsAuthored`] when the source between `open_after` and
/// `first` holds a newline — the author's own decision to stack.
pub fn authored_layout(src: &str, open_after: u32, first: u32) -> Layout {
    let (a, b) = (open_after as usize, first as usize);
    if b <= src.len() && a <= b && src[a..b].contains('\n') {
        Layout::AsAuthored
    } else {
        Layout::ByWidth
    }
}

/// A braced literal list kept on the author's lines when the author stacked
/// it, and laid out by width otherwise. `open` carries the `Name {` head, so
/// the empty form stays the caller's.
pub fn braced_list(
    items: Vec<Doc>,
    open: &str,
    close: &str,
    trailing: bool,
    layout: Layout,
) -> Doc {
    if layout == Layout::ByWidth {
        return punctuated_inner(items, open, close, ",", trailing, BreakKind::Space);
    }
    kept_inner(items, open, close, trailing)
}

/// A bracketed list (`[…]`) kept on the author's lines when the author
/// stacked it, with a trailing comma on the broken form when `trailing` is
/// set.
pub fn bracketed_list(
    items: Vec<Doc>,
    open: &str,
    close: &str,
    trailing: bool,
    layout: Layout,
) -> Doc {
    if layout == Layout::ByWidth {
        return punctuated_inner(items, open, close, ",", trailing, BreakKind::Soft);
    }
    kept_inner(items, open, close, trailing)
}

/// A bracketed run of data that *fills* its lines when it does not fit on one:
/// as many entries per line as the width allows, whatever the author's own line
/// breaks were.
///
/// The author's layout is not kept here, unlike [`bracketed_list`]: a table of
/// numbers laid one entry per line is the shape a long run falls into when broken,
/// and keeping it would keep it forever. Filling is idempotent,
/// since each entry's break decision depends only on the width.
pub fn filled_list(items: Vec<Doc>, open: &str, close: &str, trailing: bool) -> Doc {
    if items.is_empty() {
        return text(format!("{}{}", open, close));
    }
    let tail = if trailing {
        if_break(text(","), Doc::Nil)
    } else {
        Doc::Nil
    };
    group(concat(vec![
        text(open),
        indent(concat(vec![Doc::SoftLine, filled(items, ","), tail])),
        Doc::SoftLine,
        text(close),
    ]))
}

/// A list the author stacked: one entry per line, hard-broken.
fn kept_inner(items: Vec<Doc>, open: &str, close: &str, trailing: bool) -> Doc {
    if items.is_empty() {
        return text(format!("{}{}", open, close));
    }
    let body = join(items, concat(vec![text(","), Doc::HardLine]));
    let tail = if trailing { text(",") } else { Doc::Nil };
    concat(vec![
        text(open),
        indent(concat(vec![Doc::HardLine, body, tail])),
        Doc::HardLine,
        text(close),
    ])
}

/// A `separator`-delimited list inside `open`/`close`, laid out by the same
/// rule as [`punctuated`]. No trailing separator, for the same reason.
///
/// A list whose grammar names a separator other than `,` goes through here
/// rather than through `punctuated`: the separator is the grammar's, so a
/// second spelling of it would be a way for the formatter to emit a list the
/// parser cannot read back.
pub fn punctuated_with(items: Vec<Doc>, open: &str, close: &str, separator: &str) -> Doc {
    punctuated_inner(items, open, close, separator, false, BreakKind::Soft)
}

/// Join entries so a broken list *fills* its lines: each entry after the
/// first carries its own break decision (`group(Line, entry)`), and the
/// renderer's lookahead stops at the next entry's own line. Flat, the whole
/// list is one line; broken, it packs as many entries per line as fit — one
/// entry per line is wasteful when three of them fit.
pub fn filled(items: Vec<Doc>, separator: &str) -> Doc {
    let mut parts: Vec<Doc> = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            parts.push(text(separator.to_string()));
            parts.push(group(concat(vec![Doc::Line, item])));
        } else {
            parts.push(item);
        }
    }
    concat(parts)
}

/// Which break a list's delimiters use. A parenthesised list is a
/// layout-only boundary (`SoftLine`: the flat form leaves no trace); a
/// brace-delimited literal keeps a real space on its flat form (`Line`),
/// so `Name { a }` stays spaced the way the author reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakKind {
    /// Flat form erases the break entirely (parenthesised lists).
    Soft,
    /// Flat form renders as one space (brace-delimited literals).
    Space,
}

impl BreakKind {
    /// The delimiter-edge break this list shape uses.
    fn edge(self) -> Doc {
        match self {
            BreakKind::Soft => Doc::SoftLine,
            BreakKind::Space => Doc::Line,
        }
    }
}

/// Shared body of the punctuated forms.
fn punctuated_inner(
    items: Vec<Doc>,
    open: &str,
    close: &str,
    separator: &str,
    trailing: bool,
    brk: BreakKind,
) -> Doc {
    if items.is_empty() {
        return text(format!("{}{}", open, close));
    }
    let edge = brk.edge();
    // The item separator keeps a flat space (`a, b`) whatever the delimiter
    // edges do — only the edges differ between a layout-only parenthesised
    // list and a spaced brace literal.
    let body = join(items, concat(vec![text(separator), Doc::Line]));
    let tail = if trailing {
        if_break(text(separator), Doc::Nil)
    } else {
        Doc::Nil
    };
    group(concat(vec![
        text(open),
        indent(concat(vec![edge, body, tail])),
        brk.edge(),
        text(close),
    ]))
}
