//! The items a file declares at its top level, read off its tokens.
//!
//! An import is asked about while its file may hold an error, or belong to no
//! analysis at all: the declaration is found in the text, where its name, its
//! signature and its place are written.
//!
//! Entry: a text and its tokens. Exit: one [`DeclaredItem`] per declaration outside
//! every `{ … }`.

use axle_diagnostics::Span;

use axle_lexer::{SpannedToken, Token};

/// How many tokens may stand between the first modifier of a declaration and its
/// keyword: `pub(file) extern "C" unsafe fn`.
const MODIFIER_TOKENS: usize = 8;

/// A function, type or constant declared at the top level of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeclaredItem {
    pub(crate) name: String,
    pub(crate) name_span: Span,
    /// Where the declaration starts, its modifiers included.
    pub(crate) start: u32,
    /// The declaration without its body, on one line.
    pub(crate) head: String,
}

impl DeclaredItem {
    /// Every item of `text`, whose tokens are `tokens`, in the order written.
    pub(crate) fn all(text: &str, tokens: &[SpannedToken]) -> Vec<Self> {
        let mut depth = 0_usize;
        let mut items = Vec::new();
        for (at, token) in tokens.iter().enumerate() {
            match token.token {
                Token::LBrace => depth += 1,
                Token::RBrace => depth = depth.saturating_sub(1),
                _ if depth == 0 => items.extend(Self::introduced_at(text, tokens, at)),
                _ => {}
            }
        }
        items
    }

    /// Whether another file may import the item: `pub(file)` keeps it in its own.
    pub(crate) fn is_importable(&self) -> bool {
        self.head.starts_with("pub ")
    }

    /// The item whose keyword is at `at`.
    fn introduced_at(text: &str, tokens: &[SpannedToken], at: usize) -> Option<Self> {
        let keyword = tokens.get(at)?;
        if !introduces_an_item(&keyword.token) {
            return None;
        }
        let name = tokens.get(at + 1)?;
        let Token::Identifier(spelling) = &name.token else {
            return None;
        };
        let start = first_modifier(tokens, at).unwrap_or(keyword.span.start());
        let end = tokens
            .iter()
            .skip(at)
            .find(|t| matches!(t.token, Token::LBrace | Token::Semicolon))
            .map_or(name.span.end(), |t| t.span.start());
        let head = text.get(start as usize..end as usize).unwrap_or(spelling);
        Some(Self {
            name: spelling.clone(),
            name_span: name.span,
            start,
            head: head.split_whitespace().collect::<Vec<_>>().join(" "),
        })
    }
}

fn introduces_an_item(token: &Token) -> bool {
    matches!(
        token,
        Token::Fn
            | Token::Class
            | Token::Struct
            | Token::Enum
            | Token::Trait
            | Token::Exception
            | Token::Const
            | Token::TypeAlias
    )
}

/// Where the modifiers written before the keyword at `at` start.
fn first_modifier(tokens: &[SpannedToken], at: usize) -> Option<u32> {
    let before = tokens.get(at.saturating_sub(MODIFIER_TOKENS)..at)?;
    before
        .iter()
        .rev()
        .take_while(|t| !matches!(t.token, Token::RBrace | Token::Semicolon))
        .filter(|t| matches!(t.token, Token::Pub | Token::Extern | Token::Unsafe))
        .last()
        .map(|t| t.span.start())
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::SourceId;

    use super::*;
    use crate::session::code_tokens::code_tokens;

    fn heads(source: &str) -> Vec<String> {
        DeclaredItem::all(source, &code_tokens(source, SourceId::new(0)))
            .into_iter()
            .map(|item| item.head)
            .collect()
    }

    #[test]
    fn test_all_reads_the_head_of_each_kind_of_item() {
        let source = "\
@inline
pub fn add(
    a : i32,
    b : i32) : i32 { return a + b; }
struct Box<T> { v : T }
pub(file) enum Color { Red }
const LIMIT : i32 = 4;
trait Shape { fn area(self) : f64; }
@link(symbol = \"x\")
extern \"C\" fn ticks() : i64;
";
        assert_eq!(
            heads(source),
            [
                "pub fn add( a : i32, b : i32) : i32",
                "struct Box<T>",
                "pub(file) enum Color",
                "const LIMIT : i32 = 4",
                "trait Shape",
                "extern \"C\" fn ticks() : i64",
            ]
        );
    }

    #[test]
    fn test_all_leaves_out_what_is_declared_inside_another() {
        assert_eq!(
            heads("class A { fn inner() : void { } } fn outer() : void { }"),
            ["class A", "fn outer() : void"]
        );
    }

    #[test]
    fn test_all_keeps_a_declaration_being_typed() {
        assert_eq!(heads("fn half(a"), ["fn half"]);
        assert!(heads("fn").is_empty());
    }
}
