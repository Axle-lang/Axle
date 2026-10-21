//! `Display` for [`crate::Token`] — renders a token as its **source
//! spelling** (the keyword, symbol, or literal value the user typed), so
//! diagnostics read `expected a declaration, found `{`` rather than leaking
//! the internal variant name (`LBrace`). Kept out of `token.rs` so the
//! token enum stays the lexer's definitional surface and this stays the
//! one-way rendering table. Each symbolic / keyword arm mirrors its
//! `#[token("…")]` rule; the exhaustiveness of the `match` (no `_` arm)
//! makes the compiler flag any token added without a spelling.

use std::fmt::{self, Display, Formatter};

use crate::token::{kw, primitive_ty};
use crate::Token;

impl Display for Token {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let spelling = match self {
            // Literals carry their value — show it directly.
            Token::Identifier(s) => return write!(f, "`{s}`"),
            Token::IntLiteral(n) => return write!(f, "`{n}`"),
            Token::FloatLiteral(n) => return write!(f, "`{n}`"),
            Token::StringLiteral(s) => return write!(f, "\"{}\"", s.escape_default()),
            Token::CharLiteral(c) => return write!(f, "'{}'", c.escape_default()),
            Token::DocComment(_) => return write!(f, "a doc comment"),
            Token::Eof => return write!(f, "end of input"),

            // Declaration keywords (those with a `kw::` SSOT spelling are
            // sourced from it; the rest have no const and must stay literal).
            Token::Fn => "fn",
            Token::Const => kw::CONST,
            Token::Let => kw::LET,
            Token::Class => "class",
            Token::Struct => "struct",
            Token::Trait => "trait",
            Token::Enum => "enum",
            Token::TypeAlias => "type",
            Token::Exception => "exception",
            // Control flow
            Token::If => "if",
            Token::Else => "else",
            Token::For => "for",
            Token::While => "while",
            Token::Do => "do",
            Token::Match => "match",
            Token::Break => "break",
            Token::Continue => "continue",
            Token::Return => "return",
            // Literal / type keywords
            Token::True => "true",
            Token::False => "false",
            Token::Null => "null",
            Token::Void => "void",
            // Qualifiers
            Token::Static => "static",
            Token::Mut => "mut",
            Token::Own => "own",
            Token::Extern => "extern",
            Token::SizeOf => "sizeof",
            Token::OffsetOf => "offsetof",
            Token::Dyn => "dyn",
            Token::Pub => "pub",
            // OOP
            Token::New => kw::NEW,
            Token::SelfKw => kw::SELF,
            Token::Super => kw::SUPER,
            Token::Constructor => "constructor",
            Token::Drop => "drop",
            // Memory
            Token::Malloc => "malloc",
            Token::Free => "free",
            Token::Defer => "defer",
            Token::Ptr => kw::PTR,
            Token::Unsafe => kw::UNSAFE,
            // Concurrency
            Token::Spawn => "spawn",
            Token::Async => "async",
            Token::Await => "await",
            Token::Shared => kw::SHARED,
            Token::Readonly => kw::READONLY,
            Token::Synchronized => "synchronized",
            // Exceptions
            Token::Try => "try",
            Token::Catch => "catch",
            Token::Throw => "throw",
            Token::Finally => "finally",
            // Modules / misc keywords
            Token::Use => kw::USE,
            Token::As => "as",
            Token::Is => "is",
            Token::Of => "of",
            // Primitive types — sourced from the `primitive_ty::` SSOT.
            Token::TypeI8 => primitive_ty::I8,
            Token::TypeI16 => primitive_ty::I16,
            Token::TypeI32 => primitive_ty::I32,
            Token::TypeI64 => primitive_ty::I64,
            Token::TypeU8 => primitive_ty::U8,
            Token::TypeU16 => primitive_ty::U16,
            Token::TypeU32 => primitive_ty::U32,
            Token::TypeU64 => primitive_ty::U64,
            Token::TypeF32 => primitive_ty::F32,
            Token::TypeF64 => primitive_ty::F64,
            Token::TypeBoolean => primitive_ty::BOOLEAN,
            Token::TypeChar => primitive_ty::CHAR,
            Token::TypeString => primitive_ty::STRING,
            // Delimiters
            Token::LParen => "(",
            Token::RParen => ")",
            Token::LBrace => "{",
            Token::RBrace => "}",
            Token::LBracket => "[",
            Token::RBracket => "]",
            // Punctuation
            Token::Semicolon => ";",
            Token::Colon => ":",
            Token::Comma => ",",
            Token::Dot => ".",
            Token::SafeNav => "?.",
            Token::FatArrow => "=>",
            Token::At => "@",
            // Multi-char operators
            Token::EqEq => "==",
            Token::StrictEqEq => "===",
            Token::NotIs => "!is",
            Token::NotEq => "!=",
            Token::LessEq => "<=",
            Token::GreaterEq => ">=",
            Token::And => "&&",
            Token::Or => "||",
            Token::ShiftLeft => "<<",
            Token::ShiftRight => ">>",
            Token::UShiftRight => ">>>",
            Token::PlusPlus => "++",
            Token::MinusMinus => "--",
            Token::PlusAssign => "+=",
            Token::MinusAssign => "-=",
            Token::StarAssign => "*=",
            Token::SlashAssign => "/=",
            Token::PercentAssign => "%=",
            Token::AmpAssign => "&=",
            Token::PipeAssign => "|=",
            Token::CaretAssign => "^=",
            Token::ShlAssign => "<<=",
            Token::ShrAssign => ">>=",
            Token::UShrAssign => ">>>=",
            Token::AndAssign => "&&=",
            Token::OrAssign => "||=",
            Token::CoalesceAssign => "??=",
            Token::DotDotDot => "...",
            Token::DotDotEq => "..=",
            Token::DotDot => "..",
            Token::ColonColon => "::",
            // Single-char operators
            Token::Plus => "+",
            Token::Minus => "-",
            Token::Star => "*",
            Token::Slash => "/",
            Token::Percent => "%",
            Token::Assign => "=",
            Token::Less => "<",
            Token::Greater => ">",
            Token::Not => "!",
            Token::Ampersand => "&",
            Token::Pipe => "|",
            Token::Caret => "^",
            Token::Tilde => "~",
            Token::Question => "?",
            Token::QuestionQuestion => "??",
        };
        write!(f, "`{spelling}`")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every unit-variant token paired with the exact `Display` output it
    /// must render, wrapped in the surrounding backticks the `impl`
    /// applies uniformly. A token that regresses to the wrong symbol here
    /// silently corrupts every diagnostic that names it (`expected `,`,
    /// found `;``) — this table is the guard against that.
    const UNIT_TOKENS: &[(Token, &str)] = &[
        // Declaration keywords
        (Token::Fn, "`fn`"),
        (Token::Const, "`const`"),
        (Token::Let, "`let`"),
        (Token::Class, "`class`"),
        (Token::Struct, "`struct`"),
        (Token::Trait, "`trait`"),
        (Token::Enum, "`enum`"),
        (Token::TypeAlias, "`type`"),
        (Token::Exception, "`exception`"),
        // Control flow
        (Token::If, "`if`"),
        (Token::Else, "`else`"),
        (Token::For, "`for`"),
        (Token::While, "`while`"),
        (Token::Do, "`do`"),
        (Token::Match, "`match`"),
        (Token::Break, "`break`"),
        (Token::Continue, "`continue`"),
        (Token::Return, "`return`"),
        // Literal / type keywords
        (Token::True, "`true`"),
        (Token::False, "`false`"),
        (Token::Null, "`null`"),
        (Token::Void, "`void`"),
        // Qualifiers
        (Token::Static, "`static`"),
        (Token::Mut, "`mut`"),
        (Token::Own, "`own`"),
        (Token::Extern, "`extern`"),
        (Token::SizeOf, "`sizeof`"),
        (Token::OffsetOf, "`offsetof`"),
        (Token::Dyn, "`dyn`"),
        (Token::Pub, "`pub`"),
        // OOP
        (Token::New, "`new`"),
        (Token::SelfKw, "`self`"),
        (Token::Super, "`super`"),
        (Token::Constructor, "`constructor`"),
        (Token::Drop, "`drop`"),
        // Memory
        (Token::Malloc, "`malloc`"),
        (Token::Free, "`free`"),
        (Token::Defer, "`defer`"),
        (Token::Ptr, "`ptr`"),
        (Token::Unsafe, "`unsafe`"),
        // Concurrency
        (Token::Spawn, "`spawn`"),
        (Token::Async, "`async`"),
        (Token::Await, "`await`"),
        (Token::Shared, "`shared`"),
        (Token::Readonly, "`readonly`"),
        (Token::Synchronized, "`synchronized`"),
        // Exceptions
        (Token::Try, "`try`"),
        (Token::Catch, "`catch`"),
        (Token::Throw, "`throw`"),
        (Token::Finally, "`finally`"),
        // Modules / misc
        (Token::Use, "`use`"),
        (Token::As, "`as`"),
        (Token::Is, "`is`"),
        (Token::Of, "`of`"),
        // Primitive types
        (Token::TypeI8, "`i8`"),
        (Token::TypeI16, "`i16`"),
        (Token::TypeI32, "`i32`"),
        (Token::TypeI64, "`i64`"),
        (Token::TypeU8, "`u8`"),
        (Token::TypeU16, "`u16`"),
        (Token::TypeU32, "`u32`"),
        (Token::TypeU64, "`u64`"),
        (Token::TypeF32, "`f32`"),
        (Token::TypeF64, "`f64`"),
        (Token::TypeBoolean, "`bool`"),
        (Token::TypeChar, "`char`"),
        (Token::TypeString, "`string`"),
        // Delimiters
        (Token::LParen, "`(`"),
        (Token::RParen, "`)`"),
        (Token::LBrace, "`{`"),
        (Token::RBrace, "`}`"),
        (Token::LBracket, "`[`"),
        (Token::RBracket, "`]`"),
        // Punctuation
        (Token::Semicolon, "`;`"),
        (Token::Colon, "`:`"),
        (Token::Comma, "`,`"),
        (Token::Dot, "`.`"),
        (Token::SafeNav, "`?.`"),
        (Token::FatArrow, "`=>`"),
        (Token::At, "`@`"),
        // Multi-char operators
        (Token::EqEq, "`==`"),
        (Token::StrictEqEq, "`===`"),
        (Token::NotIs, "`!is`"),
        (Token::NotEq, "`!=`"),
        (Token::LessEq, "`<=`"),
        (Token::GreaterEq, "`>=`"),
        (Token::And, "`&&`"),
        (Token::Or, "`||`"),
        (Token::ShiftLeft, "`<<`"),
        (Token::ShiftRight, "`>>`"),
        (Token::UShiftRight, "`>>>`"),
        (Token::PlusPlus, "`++`"),
        (Token::MinusMinus, "`--`"),
        (Token::PlusAssign, "`+=`"),
        (Token::MinusAssign, "`-=`"),
        (Token::StarAssign, "`*=`"),
        (Token::SlashAssign, "`/=`"),
        (Token::PercentAssign, "`%=`"),
        (Token::AmpAssign, "`&=`"),
        (Token::PipeAssign, "`|=`"),
        (Token::CaretAssign, "`^=`"),
        (Token::ShlAssign, "`<<=`"),
        (Token::ShrAssign, "`>>=`"),
        (Token::UShrAssign, "`>>>=`"),
        (Token::AndAssign, "`&&=`"),
        (Token::OrAssign, "`||=`"),
        (Token::CoalesceAssign, "`??=`"),
        (Token::DotDotDot, "`...`"),
        (Token::DotDotEq, "`..=`"),
        (Token::DotDot, "`..`"),
        (Token::ColonColon, "`::`"),
        // Single-char operators
        (Token::Plus, "`+`"),
        (Token::Minus, "`-`"),
        (Token::Star, "`*`"),
        (Token::Slash, "`/`"),
        (Token::Percent, "`%`"),
        (Token::Assign, "`=`"),
        (Token::Less, "`<`"),
        (Token::Greater, "`>`"),
        (Token::Not, "`!`"),
        (Token::Ampersand, "`&`"),
        (Token::Pipe, "`|`"),
        (Token::Caret, "`^`"),
        (Token::Tilde, "`~`"),
        (Token::Question, "`?`"),
        (Token::QuestionQuestion, "`??`"),
        // Sentinels
        (Token::Eof, "end of input"),
    ];

    #[test]
    fn test_display_every_unit_token_matches_its_source_spelling() {
        // Setup: UNIT_TOKENS pairs every zero-payload variant with its
        // exact rendering. Act + assert: a keyword or symbol whose spelling
        // drifts from its `#[token("…")]` lexer rule breaks here instead
        // of surfacing as a wrong-glyph diagnostic in the field.
        for (tok, expected) in UNIT_TOKENS {
            assert_eq!(&format!("{tok}"), expected, "token: {tok:?}");
        }
    }

    /// How far a variant of `Token` is indented in its declaration.
    const VARIANT_INDENT: &str = "    ";

    /// The names of the payload-free variants of `Token`, read off the enum's
    /// declaration: a variant line is its name and a trailing comma, which no
    /// attribute, doc line or payload variant is.
    fn declared_unit_variants() -> Vec<&'static str> {
        let declaration = include_str!("token.rs")
            .split_once("pub enum Token {")
            .and_then(|(_, rest)| rest.split_once("\n}"))
            .map(|(body, _)| body)
            .expect("token.rs declares `pub enum Token { … }`");
        declaration
            .lines()
            // The declaration is cut at `\n}`, which leaves a carriage return
            // on the last variant's line when the file is checked out with
            // CRLF endings.
            .map(|line| line.trim_end_matches('\r'))
            .filter_map(|line| line.strip_prefix(VARIANT_INDENT))
            .filter_map(|rest| rest.strip_suffix(','))
            .filter(|name| name.chars().all(|c| c.is_ascii_alphanumeric()))
            .collect()
    }

    #[test]
    fn test_unit_tokens_table_is_exhaustive_against_the_enum() {
        // A variant added to the enum with no row here would render correctly
        // today and drift unnoticed tomorrow; the declaration is the list the
        // table is held to, in both directions.
        let tabulated: Vec<String> = UNIT_TOKENS
            .iter()
            .map(|(tok, _)| format!("{tok:?}"))
            .collect();
        let declared = declared_unit_variants();
        for name in &declared {
            assert!(
                tabulated.iter().any(|row| row == name),
                "`Token::{name}` has no row in UNIT_TOKENS"
            );
        }
        assert_eq!(
            tabulated.len(),
            declared.len(),
            "UNIT_TOKENS names a variant the enum does not declare, or twice"
        );
    }

    #[test]
    fn test_unit_tokens_no_two_distinct_variants_render_identically() {
        // Two different keywords/operators must never share a rendering —
        // that would make "expected `X`, found `Y`" diagnostics ambiguous.
        for (i, (tok_a, rendered_a)) in UNIT_TOKENS.iter().enumerate() {
            for (j, (tok_b, rendered_b)) in UNIT_TOKENS.iter().enumerate().skip(i + 1) {
                assert_ne!(
                    rendered_a, rendered_b,
                    "tokens at index {i} ({tok_a:?}) and {j} ({tok_b:?}) render identically"
                );
            }
        }
    }

    #[test]
    fn test_display_identifier_wraps_name_in_backticks() {
        let tok = Token::Identifier("myVar".to_string());
        assert_eq!(format!("{tok}"), "`myVar`");
    }

    #[test]
    fn test_display_int_literal_renders_bare_value() {
        let tok = Token::IntLiteral(42);
        assert_eq!(format!("{tok}"), "`42`");
        let neg = Token::IntLiteral(-7);
        assert_eq!(format!("{neg}"), "`-7`");
    }

    #[test]
    fn test_display_float_literal_renders_bare_value() {
        let tok = Token::FloatLiteral(3.5);
        assert_eq!(format!("{tok}"), "`3.5`");
    }

    #[test]
    fn test_display_string_literal_wraps_in_double_quotes() {
        let tok = Token::StringLiteral("hello".to_string());
        assert_eq!(format!("{tok}"), "\"hello\"");
    }

    #[test]
    fn test_display_string_literal_escapes_control_characters() {
        // A literal string token carrying a newline must not inject a raw
        // newline into a single-line diagnostic — `escape_default` renders
        // it as the two-character `\n` escape instead.
        let tok = Token::StringLiteral("a\nb".to_string());
        assert_eq!(format!("{tok}"), "\"a\\nb\"");
    }

    #[test]
    fn test_display_char_literal_wraps_in_single_quotes() {
        let tok = Token::CharLiteral('x');
        assert_eq!(format!("{tok}"), "'x'");
    }

    #[test]
    fn test_display_char_literal_escapes_quote() {
        let tok = Token::CharLiteral('\'');
        assert_eq!(format!("{tok}"), "'\\''");
    }

    #[test]
    fn test_display_doc_comment_renders_generic_label_not_content() {
        // A doc comment's actual text is irrelevant to a "found X"
        // diagnostic; the label is constant regardless of payload.
        let tok = Token::DocComment("/// some docs".to_string());
        assert_eq!(format!("{tok}"), "a doc comment");
    }

    #[test]
    fn test_display_eof_renders_end_of_input() {
        assert_eq!(format!("{}", Token::Eof), "end of input");
    }
}
