//! `Display` for [`crate::Token`] — renders a token as its **source
//! spelling** (the keyword, symbol, or literal value the user typed), so
//! diagnostics read `expected a declaration, found `{`` rather than leaking
//! the internal variant name (`LBrace`). Kept out of `token.rs` so the
//! token enum stays the lexer's definitional surface and this stays the
//! one-way rendering table. Each symbolic / keyword arm mirrors its
//! `#[token("…")]` rule; the exhaustiveness of the `match` (no `_` arm)
//! makes the compiler flag any token added without a spelling.

use crate::token::{kw, primitive_ty};
use crate::Token;

impl std::fmt::Display for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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
            Token::Inline => "inline",
            Token::Mut => "mut",
            Token::Own => "own",
            Token::Native => "native",
            Token::Dyn => "dyn",
            Token::Pub => "pub",
            // OOP
            Token::New => kw::NEW,
            Token::This => kw::THIS,
            Token::Super => kw::SUPER,
            Token::Extends => "extends",
            Token::Implements => "implements",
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
            Token::Volatile => kw::VOLATILE,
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
            Token::Arrow => "->",
            Token::At => "@",
            // Multi-char operators
            Token::EqEq => "==",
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
