//! Delimited lists — `(a, b, c)` and its brace-shaped siblings.
//!
//! One responsibility: turn already-lowered item documents into a list
//! that lays out flat when it fits and stacked when it does not, or
//! stays stacked because the author wrote it that way.
//!
//! Entry/exit: pure over `Doc`; reads the source only to answer whether
//! a break was the author's.

use crate::doc::Doc;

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
    let gap = src.get(open_after as usize..first as usize).unwrap_or("");
    match newline_outside_block_comments(gap) {
        true => Layout::AsAuthored,
        false => Layout::ByWidth,
    }
}

/// Whether `gap` holds a line break that is the author's own: a newline inside
/// a `/* … */` comment belongs to the comment, not to the list.
fn newline_outside_block_comments(gap: &str) -> bool {
    let mut rest = gap;
    while !rest.is_empty() {
        match rest.find("/*") {
            Some(open) => {
                if rest.get(..open).unwrap_or_default().contains('\n') {
                    return true;
                }
                let after_open = rest.get(open + 2..).unwrap_or_default();
                rest = match after_open.find("*/") {
                    Some(close) => after_open.get(close + 2..).unwrap_or_default(),
                    None => "",
                };
            }
            None => return rest.contains('\n'),
        }
    }
    false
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

/// The delimited-list shapes, built from already-lowered item documents.
impl Doc {
    /// A comma-separated list inside `open`/`close` delimiters that lays out
    /// flat (`(a, b)`) or one-per-line when it overflows. No trailing comma is
    /// written: a list that fits on one line takes none, and the form stays
    /// valid wherever the list is spelled.
    pub fn punctuated(items: Vec<Doc>, open: &str, close: &str) -> Doc {
        Self::punctuated_inner(items, open, close, ",", false, BreakKind::Soft)
    }

    /// A tuple literal. One element keeps its trailing comma on every layout,
    /// since `(a)` is a grouping, not a one-element tuple.
    pub fn tuple(items: Vec<Doc>) -> Doc {
        match <[Doc; 1]>::try_from(items) {
            Ok([only]) => Doc::concat(vec![Doc::text("("), only, Doc::text(",)")]),
            Err(items) => Self::punctuated(items, "(", ")"),
        }
    }

    /// Like [`Doc::punctuated`], but kept broken when the author wrote it
    /// broken.
    ///
    /// Fitting on one line is not the only thing a list can be judged on: a
    /// call whose arguments are three parallel expressions reads as a table
    /// when they are stacked and as a wall when they are not, and only the
    /// author knows which it is. So a list whose opening delimiter is
    /// followed by a newline in the source stays broken, and every other
    /// list is laid out by width as before.
    pub fn punctuated_kept(items: Vec<Doc>, open: &str, close: &str, layout: Layout) -> Doc {
        match layout {
            Layout::ByWidth => {
                Self::punctuated_inner(items, open, close, ",", false, BreakKind::Soft)
            }
            Layout::AsAuthored => Self::kept_inner(items, open, close, false),
        }
    }

    /// A braced literal list kept on the author's lines when the author
    /// stacked it, and laid out by width otherwise. `open` carries the
    /// `Name {` head, so the empty form stays the caller's.
    pub fn braced_list(
        items: Vec<Doc>,
        open: &str,
        close: &str,
        trailing: bool,
        layout: Layout,
    ) -> Doc {
        match layout {
            Layout::ByWidth => {
                Self::punctuated_inner(items, open, close, ",", trailing, BreakKind::Space)
            }
            Layout::AsAuthored => Self::kept_inner(items, open, close, trailing),
        }
    }

    /// A bracketed list (`[…]`) kept on the author's lines when the author
    /// stacked it, with a trailing comma on the broken form when `trailing`
    /// is set.
    pub fn bracketed_list(
        items: Vec<Doc>,
        open: &str,
        close: &str,
        trailing: bool,
        layout: Layout,
    ) -> Doc {
        match layout {
            Layout::ByWidth => {
                Self::punctuated_inner(items, open, close, ",", trailing, BreakKind::Soft)
            }
            Layout::AsAuthored => Self::kept_inner(items, open, close, trailing),
        }
    }

    /// A bracketed run of data that *fills* its lines when it does not fit on
    /// one: as many entries per line as the width allows, whatever the
    /// author's own line breaks were.
    ///
    /// The author's layout is not kept here, unlike [`Doc::bracketed_list`]: a
    /// table of numbers laid one entry per line is the shape a long run falls
    /// into when broken, and keeping it would keep it forever. Filling is
    /// idempotent, since each entry's break decision depends only on the width.
    pub fn filled_list(items: Vec<Doc>, open: &str, close: &str, trailing: bool) -> Doc {
        if items.is_empty() {
            return Doc::text(format!("{}{}", open, close));
        }
        let tail = if trailing {
            Doc::if_break(Doc::text(","), Doc::Nil)
        } else {
            Doc::Nil
        };
        Doc::concat(vec![
            Doc::text(open),
            Doc::concat(vec![Doc::SoftLine, Self::filled(items, ","), tail]).indent(),
            Doc::SoftLine,
            Doc::text(close),
        ])
        .group()
    }

    /// A `separator`-delimited list inside `open`/`close`, laid out by the
    /// same rule as [`Doc::punctuated`]. No trailing separator, for the same
    /// reason.
    ///
    /// A list whose grammar names a separator other than `,` goes through here
    /// rather than through `punctuated`: the separator is the grammar's, so a
    /// second spelling of it would be a way for the formatter to emit a list
    /// the parser cannot read back.
    pub fn punctuated_with(items: Vec<Doc>, open: &str, close: &str, separator: &str) -> Doc {
        Self::punctuated_inner(items, open, close, separator, false, BreakKind::Soft)
    }

    /// Join entries so a broken list *fills* its lines: each entry after the
    /// first carries its own break decision (`group(Line, entry)`), and the
    /// renderer's lookahead stops at the next entry's own line. Flat, the
    /// whole list is one line; broken, it packs as many entries per line as
    /// fit — one entry per line is wasteful when three of them fit.
    pub fn filled(items: Vec<Doc>, separator: &str) -> Doc {
        let mut parts: Vec<Doc> = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            if i > 0 {
                parts.push(Doc::text(separator.to_string()));
                parts.push(Doc::concat(vec![Doc::Line, item]).group());
            } else {
                parts.push(item);
            }
        }
        Doc::concat(parts)
    }

    /// A list the author stacked: one entry per line, hard-broken.
    fn kept_inner(items: Vec<Doc>, open: &str, close: &str, trailing: bool) -> Doc {
        if items.is_empty() {
            return Doc::text(format!("{}{}", open, close));
        }
        let body = Doc::join(items, Doc::concat(vec![Doc::text(","), Doc::HardLine]));
        let tail = if trailing { Doc::text(",") } else { Doc::Nil };
        Doc::concat(vec![
            Doc::text(open),
            Doc::concat(vec![Doc::HardLine, body, tail]).indent(),
            Doc::HardLine,
            Doc::text(close),
        ])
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
            return Doc::text(format!("{}{}", open, close));
        }
        let edge = brk.edge();
        // The item separator keeps a flat space (`a, b`) whatever the delimiter
        // edges do — only the edges differ between a layout-only parenthesised
        // list and a spaced brace literal.
        let body = Doc::join(items, Doc::concat(vec![Doc::text(separator), Doc::Line]));
        let tail = if trailing {
            Doc::if_break(Doc::text(separator), Doc::Nil)
        } else {
            Doc::Nil
        };
        Doc::concat(vec![
            Doc::text(open),
            Doc::concat(vec![edge, body, tail]).indent(),
            brk.edge(),
            Doc::text(close),
        ])
        .group()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_punctuated_empty_list_is_the_bare_delimiters() {
        assert_eq!(
            Doc::punctuated(Vec::new(), "(", ")"),
            Doc::Text("()".to_string())
        );
    }

    #[test]
    fn test_tuple_one_element_keeps_its_trailing_comma() {
        assert_eq!(
            Doc::tuple(vec![Doc::text("a")]),
            Doc::concat(vec![Doc::text("("), Doc::text("a"), Doc::text(",)")])
        );
    }

    #[test]
    fn test_tuple_two_elements_is_a_punctuated_list() {
        let items = || vec![Doc::text("a"), Doc::text("b")];
        assert_eq!(Doc::tuple(items()), Doc::punctuated(items(), "(", ")"));
    }

    #[test]
    fn test_punctuated_kept_by_width_equals_punctuated() {
        let items = || vec![Doc::text("a"), Doc::text("b")];
        assert_eq!(
            Doc::punctuated_kept(items(), "(", ")", Layout::ByWidth),
            Doc::punctuated(items(), "(", ")")
        );
    }

    #[test]
    fn test_punctuated_kept_as_authored_hard_breaks_every_entry() {
        let kept = Doc::punctuated_kept(vec![Doc::text("a")], "(", ")", Layout::AsAuthored);
        assert_ne!(kept, Doc::punctuated(vec![Doc::text("a")], "(", ")"));
    }

    #[test]
    fn test_authored_layout_newline_between_open_and_first_stacks() {
        assert_eq!(authored_layout("f(\n a)", 2, 4), Layout::AsAuthored);
        assert_eq!(authored_layout("f(a)", 2, 2), Layout::ByWidth);
    }

    #[test]
    fn test_authored_layout_ignores_a_newline_inside_a_block_comment() {
        let src = "f(/* multi\nline */ a, b)";
        let first = src.find('a').expect("first argument") as u32;
        assert_eq!(authored_layout(src, 2, first), Layout::ByWidth);
    }

    #[test]
    fn test_authored_layout_offset_inside_a_multibyte_char_does_not_panic() {
        // Byte 3 falls inside the two-byte `é` that spans bytes 2..4.
        let src = "f(é, b)";
        assert_eq!(authored_layout(src, 2, 3), Layout::ByWidth);
    }
}
