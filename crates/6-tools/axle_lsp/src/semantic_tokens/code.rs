//! The tokens of a file as the painter reads them: one at a time, with its
//! neighbours, and with the far end of a group known from its near end.
//!
//! Entry: the tokens of a file. Exit: [`Code`], without the doc comments, which
//! stand between two neighbours without separating them.

use std::collections::HashSet;

use axle_lexer::{SpannedToken, Token};

use super::keywords::keyword_role;
use super::legend::Tok;

/// How many tokens a list of type arguments may hold before `<` is taken for a
/// comparison. It bounds what a file full of `<` costs.
const TYPE_ARGUMENTS_LOOKAHEAD: usize = 64;

pub(super) struct Code<'t> {
    tokens: Vec<&'t SpannedToken>,
    /// For each `(`, the index of its `)`.
    closings: Vec<Option<usize>>,
}

impl<'t> Code<'t> {
    pub(super) fn of(tokens: &'t [SpannedToken]) -> Self {
        let tokens: Vec<&SpannedToken> = tokens
            .iter()
            .filter(|t| !matches!(t.token, Token::DocComment(_)))
            .collect();
        let mut closings = vec![None; tokens.len()];
        let mut open = Vec::new();
        for (at, token) in tokens.iter().enumerate() {
            match token.token {
                Token::LParen => open.push(at),
                Token::RParen => {
                    if let Some(closed) = open.pop() {
                        closings[closed] = Some(at);
                    }
                }
                _ => {}
            }
        }
        Self { tokens, closings }
    }

    pub(super) fn len(&self) -> usize {
        self.tokens.len()
    }

    pub(super) fn at(&self, at: usize) -> Option<&'t SpannedToken> {
        self.tokens.get(at).copied()
    }

    pub(super) fn token(&self, at: usize) -> Option<&'t Token> {
        self.at(at).map(|t| &t.token)
    }

    /// The token `count` places before `at`.
    pub(super) fn before(&self, at: usize, count: usize) -> Option<&'t Token> {
        self.token(at.checked_sub(count)?)
    }

    /// The token right after `at`.
    pub(super) fn after(&self, at: usize) -> Option<&'t Token> {
        self.token(at + 1)
    }

    /// The token after the `)` that closes the `(` at `at`.
    pub(super) fn after_group(&self, at: usize) -> Option<&'t Token> {
        let closing = self.closings.get(at).copied().flatten()?;
        self.token(closing + 1)
    }

    /// Whether the name at `at` is called, type arguments or not.
    pub(super) fn is_called(&self, at: usize) -> bool {
        let next = self.past_type_arguments(at + 1).unwrap_or(at + 1);
        matches!(self.token(next), Some(Token::LParen))
    }

    /// Where the code goes on after the type arguments that open at `at`; `None`
    /// when there are none there.
    pub(super) fn past_type_arguments(&self, at: usize) -> Option<usize> {
        if !matches!(self.token(at), Some(Token::Less)) {
            return None;
        }
        let mut depth = 0_i32;
        let window = at..at + TYPE_ARGUMENTS_LOOKAHEAD;
        for here in window {
            let token = self.token(here)?;
            depth += match token {
                Token::Less => 1,
                Token::Greater => -1,
                Token::ShiftRight => -2,
                Token::UShiftRight => -3,
                other if may_stand_in_a_type(other) => 0,
                _ => return None,
            };
            if depth <= 0 {
                return Some(here + 1);
            }
        }
        None
    }

    /// Whether the signature whose name is at `at` has a body.
    pub(super) fn has_body(&self, at: usize) -> bool {
        let rest = self.tokens.iter().skip(at);
        let end = rest
            .map(|t| &t.token)
            .find(|t| matches!(t, Token::LBrace | Token::RBrace | Token::Semicolon));
        matches!(end, Some(Token::LBrace))
    }
}

/// Whether `token` may be written between the `<` and the `>` of type arguments.
fn may_stand_in_a_type(token: &Token) -> bool {
    match token {
        Token::Identifier(_)
        | Token::IntLiteral(_)
        | Token::ColonColon
        | Token::Comma
        | Token::Pipe
        | Token::LBracket
        | Token::RBracket
        | Token::LParen
        | Token::RParen
        | Token::FatArrow
        | Token::Ptr
        | Token::Null
        | Token::Extern => true,
        other => keyword_role(other).is_some_and(|role| role.kind == Tok::BuiltinType),
    }
}

/// The generic parameters a file declares: `T` in `class Box<T>`.
#[derive(Default)]
pub(super) struct GenericParameters<'t> {
    declarations: HashSet<usize>,
    names: HashSet<&'t str>,
}

impl<'t> GenericParameters<'t> {
    pub(super) fn of(code: &Code<'t>) -> Self {
        let mut found = Self::default();
        for at in 0..code.len() {
            if opens_parameters(code, at) {
                found.read(code, at);
            }
        }
        found
    }

    /// The names of the list that opens at `at`; what follows a `:` is a bound.
    fn read(&mut self, code: &Code<'t>, at: usize) {
        let mut depth = 0_i32;
        for here in at..at + TYPE_ARGUMENTS_LOOKAHEAD {
            match code.token(here) {
                Some(Token::Less) => depth += 1,
                Some(Token::Greater) => depth -= 1,
                Some(Token::ShiftRight) => depth -= 2,
                Some(Token::Identifier(name)) => {
                    let opens_an_entry =
                        matches!(code.before(here, 1), Some(Token::Less | Token::Comma));
                    if depth == 1 && opens_an_entry {
                        self.declarations.insert(here);
                        self.names.insert(name);
                    }
                }
                Some(Token::LBrace | Token::LParen | Token::Semicolon) | None => return,
                Some(_) => {}
            }
            if depth <= 0 {
                return;
            }
        }
    }

    pub(super) fn is_declared_at(&self, at: usize) -> bool {
        self.declarations.contains(&at)
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }
}

/// Whether a `<` at `at` follows the name a declaration introduces.
fn opens_parameters(code: &Code<'_>, at: usize) -> bool {
    let is_list = matches!(code.token(at), Some(Token::Less));
    let follows_a_name = matches!(code.before(at, 1), Some(Token::Identifier(_)));
    let introduces = matches!(
        code.before(at, 2),
        Some(
            Token::Fn
                | Token::Class
                | Token::Struct
                | Token::Trait
                | Token::Enum
                | Token::Exception
                | Token::TypeAlias
        )
    );
    is_list && follows_a_name && introduces
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::SourceId;

    use super::*;
    use crate::session::code_tokens::code_tokens;

    fn with_code<R>(source: &str, ask: impl FnOnce(&Code<'_>) -> R) -> R {
        let tokens = code_tokens(source, SourceId::new(0));
        ask(&Code::of(&tokens))
    }

    #[test]
    fn test_is_called_sees_through_type_arguments_only() {
        assert!(with_code("f(x)", |code| code.is_called(0)));
        assert!(with_code("f<Box<Box<i32>>>(x)", |code| code.is_called(0)));
        assert!(!with_code("a < b + (c)", |code| code.is_called(0)));
        assert!(!with_code("a", |code| code.is_called(0)));
    }

    #[test]
    fn test_after_group_skips_the_groups_inside() {
        let arrow = |code: &Code<'_>| code.after_group(0) == Some(&Token::FatArrow);
        assert!(with_code("((a), b) => c", arrow));
        assert!(!with_code("((a), b => c", arrow));
    }

    #[test]
    fn test_generic_parameters_leave_out_the_bounds() {
        with_code("class Map<K : Hash, V> { } fn f() { a < b; }", |code| {
            let generics = GenericParameters::of(code);
            assert!(generics.contains("K") && generics.contains("V"));
            assert!(!generics.contains("Hash") && !generics.contains("b"));
        });
    }

    #[test]
    fn test_has_body_stops_at_the_end_of_the_signature() {
        assert!(with_code("fn f() : i32 { }", |code| code.has_body(1)));
        assert!(!with_code("fn f() : i32; fn g() { }", |code| code.has_body(1)));
    }
}
