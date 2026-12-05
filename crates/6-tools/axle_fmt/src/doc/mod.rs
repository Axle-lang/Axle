//! The document IR — a Wadler/Prettier-style algebra the lowering layer
//! builds and [`layout`](crate::doc::layout) renders.
//!
//! Lowering an AST node produces a [`Doc`] tree of intent ("here is a
//! soft break", "indent this", "this group fits on one line or breaks as
//! a unit") without committing to a concrete column. The renderer then
//! resolves every [`Doc::Group`] against the configured line width.
//!
//! Entry invariant: a [`Doc`] is a pure value, free of source offsets.
//! Exit invariant: none — the renderer turns it into a `String`.

pub mod layout;

/// A piece of the document algebra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doc {
    /// The empty document — renders to nothing.
    Nil,
    /// Literal text that never contains a newline.
    Text(String),
    /// A line of source copied as written: like [`Doc::Text`], but the renderer
    /// keeps its trailing whitespace, which may be inside a string literal that
    /// spans lines.
    Verbatim(String),
    /// A space when its enclosing group is flat, a newline (+ indent)
    /// when the group is broken.
    Line,
    /// Nothing when its enclosing group is flat, a newline (+ indent)
    /// when the group is broken.
    SoftLine,
    /// Always a newline (+ indent), regardless of group mode. A group
    /// containing one can never lay out flat.
    HardLine,
    /// A sequence rendered left to right.
    Concat(Vec<Doc>),
    /// A unit the renderer lays out flat if it fits, else broken.
    Group(Box<Doc>),
    /// Increase the indentation of every break inside by one level.
    Indent(Box<Doc>),
    /// Render the first document when the enclosing group is broken, the
    /// second when it is flat. The standard Prettier primitive behind a
    /// trailing comma that only appears once a list wraps.
    IfBreak(Box<Doc>, Box<Doc>),
}

impl Doc {
    /// Literal text.
    pub fn text(s: impl Into<String>) -> Doc {
        Doc::Text(s.into())
    }

    /// The documents rendered left to right.
    pub fn concat(parts: Vec<Doc>) -> Doc {
        Doc::Concat(parts)
    }

    /// `parts` with `sep` between each pair.
    pub fn join(parts: Vec<Doc>, sep: Doc) -> Doc {
        let mut out = Vec::with_capacity(parts.len().saturating_mul(2));
        for (i, p) in parts.into_iter().enumerate() {
            if i > 0 {
                out.push(sep.clone());
            }
            out.push(p);
        }
        Doc::Concat(out)
    }

    /// `broken` when the enclosing group breaks, `flat` when it stays on one
    /// line.
    pub fn if_break(broken: Doc, flat: Doc) -> Doc {
        Doc::IfBreak(Box::new(broken), Box::new(flat))
    }

    /// This document as a breakable group.
    pub fn group(self) -> Doc {
        Doc::Group(Box::new(self))
    }

    /// This document with every break inside indented by one level.
    pub fn indent(self) -> Doc {
        Doc::Indent(Box::new(self))
    }

    /// This document with every break resolved flat, so the renderer can never
    /// put a newline inside it.
    ///
    /// A [`Doc::Group`] only *prefers* one line; the width decides. That is the
    /// wrong contract for a document that is part of a token rather than part
    /// of the layout — the `${…}` hole of a string literal, where a break the
    /// renderer chose lands between the quotes and rewrites the literal.
    /// Resolving the breaks here rather than at render time means the
    /// flattened document carries none: nothing downstream has a decision left
    /// to take, and the fitting scan measures it as the text it is.
    pub fn flattened(self) -> Doc {
        match self {
            Doc::Nil | Doc::Text(_) | Doc::Verbatim(_) => self,
            // A hard line is forced against the *layout*; inside a token there
            // is no layout to force. A space keeps the two sides apart, which
            // is all the break was carrying.
            Doc::Line | Doc::HardLine => Doc::Text(" ".to_string()),
            Doc::SoftLine => Doc::Nil,
            Doc::Concat(parts) => Doc::Concat(parts.into_iter().map(Doc::flattened).collect()),
            Doc::Group(inner) | Doc::Indent(inner) => inner.flattened(),
            Doc::IfBreak(_, when_flat) => when_flat.flattened(),
        }
    }

    /// The first character the document prints when laid out flat, or `None`
    /// when it prints nothing before its first break.
    ///
    /// A prefix operator asks it of its operand: two operator characters that
    /// meet lex as one longer token (`-` then `-x` reads `--x`).
    pub fn first_char(&self) -> Option<char> {
        let mut pending: Vec<&Doc> = vec![self];
        while let Some(d) = pending.pop() {
            match d {
                Doc::Nil => {}
                Doc::Text(s) | Doc::Verbatim(s) => {
                    if let Some(c) = s.chars().next() {
                        return Some(c);
                    }
                }
                Doc::Line | Doc::SoftLine | Doc::HardLine => return None,
                Doc::Concat(parts) => pending.extend(parts.iter().rev()),
                Doc::Group(inner) | Doc::Indent(inner) => pending.push(inner),
                Doc::IfBreak(_, when_flat) => pending.push(when_flat),
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_join_inserts_separator_between_pairs() {
        let d = Doc::join(
            vec![Doc::text("a"), Doc::text("b"), Doc::text("c")],
            Doc::text(", "),
        );
        assert_eq!(
            d,
            Doc::Concat(vec![
                Doc::Text("a".into()),
                Doc::Text(", ".into()),
                Doc::Text("b".into()),
                Doc::Text(", ".into()),
                Doc::Text("c".into()),
            ])
        );
    }

    #[test]
    fn test_first_char_sees_through_wrappers_and_empty_text() {
        let d = Doc::concat(vec![Doc::Nil, Doc::text(""), Doc::text("-x").indent()]).group();
        assert_eq!(d.first_char(), Some('-'));
    }

    #[test]
    fn test_first_char_stops_at_a_break() {
        assert_eq!(
            Doc::concat(vec![Doc::SoftLine, Doc::text("x")]).first_char(),
            None
        );
        assert_eq!(Doc::Nil.first_char(), None);
    }

    #[test]
    fn test_join_empty_is_empty_concat() {
        let d = Doc::join(vec![], Doc::text(","));
        assert_eq!(d, Doc::Concat(vec![]));
    }

    #[test]
    fn test_flattened_resolves_breaks_and_unwraps_groups() {
        let d = Doc::concat(vec![
            Doc::text("a"),
            Doc::Line,
            Doc::SoftLine,
            Doc::text("b").indent().group(),
            Doc::if_break(Doc::text("!"), Doc::text("?")),
        ]);
        assert_eq!(
            d.flattened(),
            Doc::Concat(vec![
                Doc::Text("a".into()),
                Doc::Text(" ".into()),
                Doc::Nil,
                Doc::Text("b".into()),
                Doc::Text("?".into()),
            ])
        );
    }
}
