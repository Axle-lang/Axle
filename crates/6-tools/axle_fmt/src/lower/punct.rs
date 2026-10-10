//! Delimited lists — `(a, b, c)` and its brace-shaped siblings.
//!
//! One responsibility: turn already-lowered item documents into a list
//! that lays out flat when it fits and stacked when it does not, or
//! stays stacked because the author wrote it that way.
//!
//! Entry/exit: pure over `Doc`; reads the source only to answer whether
//! a break was the author's.

use super::LowerCtx;
use crate::doc::{concat, group, if_break, indent, join, text, Doc};

/// A comma-separated list inside `open`/`close` delimiters that lays out
/// flat (`(a, b)`) or one-per-line when it overflows. No trailing comma:
/// the surface grammar rejects one in a call-argument / parameter / tuple
/// list, so this form stays universally valid.
pub fn punctuated(_cx: &LowerCtx, items: Vec<Doc>, open: &str, close: &str) -> Doc {
    punctuated_inner(items, open, close, ",", false)
}

/// Like [`punctuated`], but emits a trailing comma on the broken form
/// when [`FmtConfig::trailing_comma`] is set. Used only where the grammar
/// accepts one — brace-delimited array and struct-literal lists.
pub fn punctuated_with_trailing(cx: &LowerCtx, items: Vec<Doc>, open: &str, close: &str) -> Doc {
    punctuated_inner(items, open, close, ",", cx.cfg.trailing_comma)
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
        return punctuated_inner(items, open, close, ",", false);
    }
    if items.is_empty() {
        return text(format!("{}{}", open, close));
    }
    let body = join(items, concat(vec![text(","), Doc::HardLine]));
    concat(vec![
        text(open),
        indent(concat(vec![Doc::HardLine, body])),
        Doc::HardLine,
        text(close),
    ])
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

/// A `separator`-delimited list inside `open`/`close`, laid out by the same
/// rule as [`punctuated`]. No trailing separator, for the same reason.
///
/// A list whose grammar names a separator other than `,` goes through here
/// rather than through `punctuated`: the separator is the grammar's, so a
/// second spelling of it would be a way for the formatter to emit a list the
/// parser cannot read back.
pub fn punctuated_with(items: Vec<Doc>, open: &str, close: &str, separator: &str) -> Doc {
    punctuated_inner(items, open, close, separator, false)
}

/// Shared body of the punctuated forms.
fn punctuated_inner(
    items: Vec<Doc>,
    open: &str,
    close: &str,
    separator: &str,
    trailing: bool,
) -> Doc {
    if items.is_empty() {
        return text(format!("{}{}", open, close));
    }
    let body = join(items, concat(vec![text(separator), Doc::Line]));
    let tail = if trailing {
        if_break(text(separator), Doc::Nil)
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
