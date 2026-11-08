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

pub use layout::layout;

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

/// Wrap literal text.
pub fn text(s: impl Into<String>) -> Doc {
    Doc::Text(s.into())
}

/// Concatenate a list of documents.
pub fn concat(parts: Vec<Doc>) -> Doc {
    Doc::Concat(parts)
}

/// Mark a document as a breakable group.
pub fn group(d: Doc) -> Doc {
    Doc::Group(Box::new(d))
}

/// Indent every break inside a document by one level.
pub fn indent(d: Doc) -> Doc {
    Doc::Indent(Box::new(d))
}

/// Render `broken` when the enclosing group breaks, `flat` when it
/// stays on one line.
pub fn if_break(broken: Doc, flat: Doc) -> Doc {
    Doc::IfBreak(Box::new(broken), Box::new(flat))
}

/// `d` with every break resolved flat, so the renderer can never put a
/// newline inside it.
///
/// A [`Doc::Group`] only *prefers* one line; the width decides. That is the
/// wrong contract for a document that is part of a token rather than part of
/// the layout — the `${…}` hole of a string literal, where a break the
/// renderer chose lands between the quotes and rewrites the literal. Resolving
/// the breaks here rather than at render time means the flattened document
/// carries none: nothing downstream has a decision left to take, and the
/// fitting scan measures it as the text it is.
pub fn flat(d: Doc) -> Doc {
    match d {
        Doc::Nil | Doc::Text(_) | Doc::Verbatim(_) => d,
        // A hard line is forced against the *layout*; inside a token there is
        // no layout to force. A space keeps the two sides apart, which is all
        // the break was carrying.
        Doc::Line | Doc::HardLine => Doc::Text(" ".to_string()),
        Doc::SoftLine => Doc::Nil,
        Doc::Concat(parts) => Doc::Concat(parts.into_iter().map(flat).collect()),
        Doc::Group(inner) | Doc::Indent(inner) => flat(*inner),
        Doc::IfBreak(_, when_flat) => flat(*when_flat),
    }
}

/// Join `parts` with `sep` between each pair.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_join_inserts_separator_between_pairs() {
        let d = join(vec![text("a"), text("b"), text("c")], text(", "));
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
    fn test_join_empty_is_empty_concat() {
        let d = join(vec![], text(","));
        assert_eq!(d, Doc::Concat(vec![]));
    }
}
