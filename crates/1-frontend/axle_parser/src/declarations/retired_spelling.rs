//! Words that once introduced a declaration and are ordinary identifiers.
//!
//! Such a word reaches the declaration parsers as a name where a declaration
//! was expected, and earns a message about a misplaced statement or a malformed
//! field: accurate about the token, useless about the cause. The refusal here
//! names what to write instead.
//!
//! A word is refused only ahead of a declaration keyword, so a variable or a
//! field called `native` or `async` keeps working.

use axle_ast::Span;
use axle_lexer::Token;

use crate::declarations::structs::trait_impl;
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

impl Parser {
    /// Refuse a retired word the cursor opens a declaration with.
    ///
    /// `async` is recorded and stepped over, so the declaration behind it keeps
    /// its modifiers and the word is the one error. `native` refuses the whole
    /// declaration: a bodiless `native fn` would not parse without it either.
    pub(crate) fn refuse_retired_spelling(&mut self) -> Result<(), ParseError> {
        let Token::Identifier(word) = self.peek() else {
            return Ok(());
        };
        let hint = match (word.as_str(), self.peek_ahead(1)) {
            (messages::RETIRED_NATIVE_SPELLING, Token::Fn | Token::Struct | Token::Class) => {
                return Err(self.error_hint(
                    messages::ERR_NATIVE_IS_NOT_A_KEYWORD,
                    messages::HINT_EXTERN_ABI,
                ));
            }
            (messages::RETIRED_ASYNC_SPELLING, Token::Fn | Token::Static | Token::Extern) => {
                messages::HINT_ASYNC_FN
            }
            (
                messages::RETIRED_ASYNC_SPELLING,
                Token::Class
                | Token::Struct
                | Token::Enum
                | Token::Trait
                | Token::Exception
                | Token::TypeAlias
                | Token::Use
                | Token::Const
                | Token::Let
                | Token::Var,
            ) => messages::HINT_ASYNC_DECLARATION,
            (messages::RETIRED_ASYNC_SPELLING, Token::Identifier(next))
                if next == trait_impl::IMPL =>
            {
                messages::HINT_ASYNC_DECLARATION
            }
            _ => return Ok(()),
        };
        self.add_error(self.error_hint(messages::ERR_ASYNC_IS_NOT_A_KEYWORD, hint));
        self.advance();
        Ok(())
    }

    /// The refusal owed to `async { … }`, where `name` is the word at `span`
    /// that stands before the brace.
    pub(crate) fn retired_async_block(&self, name: &str, span: Span) -> Option<ParseError> {
        (name == messages::RETIRED_ASYNC_SPELLING).then(|| {
            ParseError::with_hint(
                messages::ERR_ASYNC_IS_NOT_A_KEYWORD,
                span,
                messages::HINT_ASYNC_BLOCK,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_lexer::tokenize;

    use crate::messages;
    use crate::parse_recovering;

    fn errors_of(source: &str) -> Vec<(String, Option<String>)> {
        let (_, errors) = parse_recovering(tokenize(source).expect("lex"));
        errors.into_iter().map(|e| (e.message, e.hint)).collect()
    }

    #[test]
    fn test_retired_spelling_async_declaration_is_refused_once_with_what_to_write() {
        for source in [
            "async fn f() : i32 { return 1; }",
            "pub async fn f() : i32 { return 1; }",
            "async extern \"C\" fn f() : i32;",
            "class C { async fn f(self) : i32 { return 1; } }",
            "class C { static async fn f() : i32 { return 1; } }",
        ] {
            assert_eq!(
                errors_of(source),
                [(
                    messages::ERR_ASYNC_IS_NOT_A_KEYWORD.to_string(),
                    Some(messages::HINT_ASYNC_FN.to_string())
                )],
                "{source}"
            );
        }
    }

    #[test]
    fn test_retired_spelling_async_ahead_of_a_type_says_to_drop_it() {
        for source in [
            "async class C { }",
            "pub async struct S { x : i32 }",
            "async enum E { A }",
            "async trait T { }",
            "async impl T for C { }",
            "async use crate::math::add;",
        ] {
            assert_eq!(
                errors_of(source),
                [(
                    messages::ERR_ASYNC_IS_NOT_A_KEYWORD.to_string(),
                    Some(messages::HINT_ASYNC_DECLARATION.to_string())
                )],
                "{source}"
            );
        }
    }

    #[test]
    fn test_retired_spelling_async_block_is_refused_with_what_to_write() {
        let errors = errors_of("fn f() : void { let b = async { return 1; }; }");
        assert_eq!(errors[0].0, messages::ERR_ASYNC_IS_NOT_A_KEYWORD);
        assert_eq!(errors[0].1.as_deref(), Some(messages::HINT_ASYNC_BLOCK));
    }

    #[test]
    fn test_retired_spelling_a_name_spelled_async_is_accepted() {
        let source = "class C { async : bool; }\n\
                      fn async(async : bool) : bool { if async { return true; } return async; }";
        assert!(errors_of(source).is_empty());
    }
}
