//! The role of each word the lexer reserves.
//!
//! Entry: a token. Exit: its [`Role`], or `None` for a name, a literal or a symbol,
//! which the place they stand in decides.

use axle_lexer::Token;

use super::legend::{Mod, Tok};
use super::role::Role;

/// The role of a reserved word, or `None` for every
/// other token. Spelling, punctuation and literals are not coloured here.
pub(super) fn keyword_role(token: &Token) -> Option<Role> {
    let role = match token {
        Token::If
        | Token::Else
        | Token::Match
        | Token::For
        | Token::While
        | Token::Do
        | Token::Break
        | Token::Continue
        | Token::Return
        | Token::Try
        | Token::Catch
        | Token::Finally
        | Token::Throw
        | Token::Defer
        | Token::Await => Role::of(Tok::Keyword).with(Mod::ControlFlow),
        Token::Unsafe => Role::of(Tok::Keyword).with(Mod::Unsafe),
        Token::Own | Token::Mut | Token::Var | Token::Drop => {
            Role::of(Tok::Keyword).with(Mod::Ownership)
        }
        Token::SelfKw => Role::of(Tok::SelfKeyword),
        Token::True | Token::False => Role::of(Tok::Boolean),
        Token::Null => Role::of(Tok::NullLiteral),
        Token::TypeI8
        | Token::TypeI16
        | Token::TypeI32
        | Token::TypeI64
        | Token::TypeU8
        | Token::TypeU16
        | Token::TypeU32
        | Token::TypeU64
        | Token::TypeF32
        | Token::TypeF64
        | Token::TypeBoolean
        | Token::TypeChar
        | Token::TypeString
        | Token::Void => Role::of(Tok::BuiltinType),
        Token::Fn
        | Token::Const
        | Token::Let
        | Token::Class
        | Token::Struct
        | Token::Trait
        | Token::Enum
        | Token::TypeAlias
        | Token::Exception
        | Token::Static
        | Token::Extern
        | Token::Pub
        | Token::New
        | Token::Super
        | Token::SizeOf
        | Token::OffsetOf
        | Token::Ptr
        | Token::Spawn
        | Token::Readonly
        | Token::Synchronized
        | Token::Use
        | Token::As
        | Token::Is
        | Token::Of => Role::of(Tok::Keyword),
        _ => return None,
    };
    Some(role)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::SourceId;
    use axle_lexer::{tokenize_recovering, KEYWORDS};

    use super::*;

    const CONTROL_FLOW_WORDS: [&str; 15] = [
        "if", "else", "match", "for", "while", "do", "break", "continue", "return", "try", "catch",
        "finally", "throw", "defer", "await",
    ];

    fn first_token(word: &str) -> Token {
        tokenize_recovering(word, SourceId::ANONYMOUS)
            .0
            .into_iter()
            .next()
            .expect("a word lexes to a token")
            .token
    }

    /// Every reserved word the lexer lists is painted: a keyword added to the
    /// lexer and not here would stay uncoloured in silence.
    #[test]
    fn test_keyword_role_covers_every_reserved_word() {
        for word in KEYWORDS {
            assert!(
                keyword_role(&first_token(word)).is_some(),
                "reserved word `{word}` has no lexical colour"
            );
        }
    }

    #[test]
    fn test_keyword_role_marks_exactly_the_control_flow_words() {
        let control_flow = Mod::ControlFlow.bit();
        for word in KEYWORDS {
            let role = keyword_role(&first_token(word)).expect("listed words are painted");
            let expected = CONTROL_FLOW_WORDS.contains(word);
            assert_eq!(
                role.modifiers & control_flow != 0,
                expected,
                "`{word}` control-flow modifier"
            );
        }
    }

    #[test]
    fn test_keyword_role_gives_self_and_literals_their_own_types() {
        assert_eq!(
            keyword_role(&Token::SelfKw),
            Some(Role::of(Tok::SelfKeyword))
        );
        assert_eq!(keyword_role(&Token::True), Some(Role::of(Tok::Boolean)));
        assert_eq!(keyword_role(&Token::False), Some(Role::of(Tok::Boolean)));
        assert_eq!(keyword_role(&Token::Null), Some(Role::of(Tok::NullLiteral)));
        assert_eq!(
            keyword_role(&Token::TypeI32),
            Some(Role::of(Tok::BuiltinType))
        );
        assert_eq!(
            keyword_role(&Token::Unsafe),
            Some(Role::of(Tok::Keyword).with(Mod::Unsafe))
        );
    }

    #[test]
    fn test_keyword_role_ignores_punctuation_and_names() {
        assert_eq!(keyword_role(&Token::Semicolon), None);
        assert_eq!(keyword_role(&Token::Plus), None);
        assert_eq!(keyword_role(&Token::Identifier("name".to_string())), None);
    }
}
