//! The token set, and the one table that spells it.
//!
//! A word or a symbol is written once, as a row of [`token_rules!`]. The row is
//! the rule the lexer matches, the text a diagnostic quotes
//! ([`Token::spelling`]) and, for a word, its place in the list of reserved
//! words tooling reads ([`KEYWORDS`]).
//!
//! The longest match wins whatever the order of the rows: `>>>=` is one token
//! beside `>>>`, `>>` and `>`, and a generic close `Box<Box<i64>>` ends on `>>`,
//! which the parser splits.

use std::mem;

use logos::Logos;

use crate::literals::escape::Quote;
use crate::literals::text::Text;
use crate::literals::{doc_comment, number, quoted};
use crate::refusal::{unclosed_comment, Refusal};
use crate::trivia::{CommentForm, Comments};

/// Builds [`Token`] and the tables that mirror it from one row per spelling.
///
/// The tokens that carry a value have no fixed spelling: their rules are
/// written in the enum below.
macro_rules! token_rules {
    (
        keywords { $( $(#[$word_doc:meta])* $word:literal => $Word:ident, )* }
        primitive_types { $( $(#[$type_doc:meta])* $ty:literal => $Type:ident, )* }
        symbols { $( $(#[$symbol_doc:meta])* $symbol:literal => $Symbol:ident, )* }
    ) => {
        /// One token of a source file.
        #[derive(Logos, Debug, Clone, PartialEq)]
        #[logos(error = Refusal, extras = Comments)]
        #[logos(skip r"[ \t\r\n]+")]
        #[logos(skip(r"//[^\n]*", |lexer| Comments::meet(lexer, CommentForm::Line), allow_greedy = true))]
        // The non-nested comment grammar, spelled out so that a run of stars
        // before the closing slash (`**/`) and an empty `/**/` both close.
        #[logos(skip(r"/\*[^*]*\*+([^/*][^*]*\*+)*/", |lexer| Comments::meet(lexer, CommentForm::Block)))]
        // The longest match reaches this rule only when no `*/` follows.
        #[logos(skip(r"/\*", unclosed_comment))]
        pub enum Token {
            $( $(#[$word_doc])* #[token($word)] $Word, )*
            $( $(#[$type_doc])* #[token($ty)] $Type, )*
            $( $(#[$symbol_doc])* #[token($symbol)] $Symbol, )*

            /// A whole number, in any radix.
            #[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", number::integer)]
            #[regex(r"0[bB][01][01_]*", number::integer)]
            #[regex(r"0[oO][0-7][0-7_]*", number::integer)]
            #[regex(r"[0-9][0-9_]*", number::integer)]
            #[regex(r"[0-9][0-9_]*[a-zA-Z][a-zA-Z0-9_]*", number::run_into_letters, priority = 1)]
            IntLiteral(u64),

            /// A number with a decimal point.
            #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", number::float)]
            #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?[a-zA-Z][a-zA-Z0-9_]*", number::run_into_letters, priority = 1)]
            FloatLiteral(f64),

            /// A string, written `"…"` or `` `…` ``. Both may hold
            /// `${…}` holes; the backtick form also spans lines.
            #[regex(r#""([^"\\\r\n]|\\[^\r\n])*""#, |lexer| quoted::text(lexer, Quote::Double))]
            #[regex(r#""([^"\\\r\n]|\\[^\r\n])*\\?"#, quoted::unclosed_on_its_line)]
            #[regex(r"`([^`\\]|\\[\s\S])*`", |lexer| quoted::text(lexer, Quote::Backtick))]
            #[regex(r"`", quoted::unclosed_template)]
            StringLiteral(Text),

            /// One character, written `'c'`.
            #[regex(r"'([^'\\\r\n]|\\[^\r\n])*'", quoted::character)]
            #[regex(r"'([^'\\\r\n]|\\[^\r\n])*\\?", quoted::unclosed_on_its_line)]
            CharLiteral(char),

            /// The text of one `/// …` line.
            #[regex(r"///[^\n]*", doc_comment, allow_greedy = true)]
            DocComment(Box<str>),

            /// A name.
            #[regex(r"[a-zA-Z_][a-zA-Z0-9_]*", |lexer| lexer.slice().to_string(), priority = 1)]
            Identifier(String),

            /// The end of the source; the last token of every stream.
            Eof,
        }

        impl Token {
            /// How a token with one fixed spelling is written; `None` for one
            /// that carries a value, and for the end of the source.
            pub const fn spelling(&self) -> Option<&'static str> {
                match self {
                    $( Token::$Word => Some($word), )*
                    $( Token::$Type => Some($ty), )*
                    $( Token::$Symbol => Some($symbol), )*
                    Token::IntLiteral(_)
                    | Token::FloatLiteral(_)
                    | Token::StringLiteral(_)
                    | Token::CharLiteral(_)
                    | Token::DocComment(_)
                    | Token::Identifier(_)
                    | Token::Eof => None,
                }
            }
        }

        /// Every reserved word, the primitive type names included: the lexer
        /// reads each as its own token, so none can name a variable, a
        /// function, a field or a type.
        pub const KEYWORDS: &[&str] = &[ $( $word, )* $( $ty, )* ];

        /// Every token with a fixed spelling.
        #[cfg(test)]
        pub(crate) const FIXED_TOKENS: &[Token] =
            &[ $( Token::$Word, )* $( Token::$Type, )* $( Token::$Symbol, )* ];

        /// Every primitive type name, in declaration order. `void` is not a
        /// value type: it is a keyword ([`kw::VOID`]), and a caller that accepts
        /// it in type position adds it.
        const PRIMITIVE_TYPES: &[&str] = &[ $( $ty, )* ];
    };
}

/// A source holds tokens by the thousand, so a value that would widen them all
/// is boxed. A name is not: the spare bits of its `String` hold the tag.
const _: () = assert!(mem::size_of::<Token>() == mem::size_of::<String>());

token_rules! {
    keywords {
        // Declarations
        "fn" => Fn,
        "const" => Const,
        "let" => Let,
        /// `var name = value;` — a binding the body may reassign.
        "var" => Var,
        "class" => Class,
        "struct" => Struct,
        /// `trait Name { … }` — the named, open capability contract
        /// (a class meets it by declaring `: Trait`).
        "trait" => Trait,
        "enum" => Enum,
        "type" => TypeAlias,
        "exception" => Exception,

        // Control flow
        "if" => If,
        "else" => Else,
        "for" => For,
        "while" => While,
        "do" => Do,
        "match" => Match,
        "break" => Break,
        "continue" => Continue,
        "return" => Return,

        // Literals and the absent type
        "true" => True,
        "false" => False,
        "null" => Null,
        "void" => Void,

        // Qualifiers
        "static" => Static,
        "mut" => Mut,
        "own" => Own,
        /// `extern "C"` — the C-boundary marker. On a body-less `fn` it
        /// imports a foreign symbol, on a `fn` with a body it exports one,
        /// on a `struct` / `class` it freezes the layout to C's, and in type
        /// position it spells a thin C function pointer. The ABI string that
        /// follows is part of the grammar, not of this token.
        "extern" => Extern,

        // Visibility
        /// The visibility keyword. On a top-level item it exports across the
        /// crate boundary; on a field it is the public marker. It is the only
        /// one: the rung is read out of the `pub(…)` parentheses, and
        /// `public` / `private` / `protected` carry no token — they lex as
        /// ordinary identifiers.
        "pub" => Pub,

        // Classes
        "new" => New,
        "self" => SelfKw,
        "super" => Super,
        /// Reserved class-member name introducing the user destructor —
        /// `drop() { … }`. The compiler still synthesises field-cleanup, this
        /// body runs first.
        "drop" => Drop,

        // Memory
        "defer" => Defer,
        /// `sizeof<T>()` — the byte size of a type, as a compile-time
        /// constant. A keyword rather than a library function because it
        /// takes a *type* where a function takes a value.
        "sizeof" => SizeOf,
        /// `offsetof(T, field)` — the byte offset of a field within a type
        /// whose layout is promised. Same reason as [`Self::SizeOf`], plus a
        /// field *name* in a position no expression could occupy.
        "offsetof" => OffsetOf,
        "ptr" => Ptr,
        "unsafe" => Unsafe,

        // Concurrency
        "spawn" => Spawn,
        "await" => Await,
        "readonly" => Readonly,
        "synchronized" => Synchronized,

        // Exceptions
        "try" => Try,
        "catch" => Catch,
        "throw" => Throw,
        "finally" => Finally,

        // Modules
        /// `use a::b::c;` / `use a::b::{X, Y as Z};`.
        "use" => Use,

        // Misc
        "as" => As,
        "is" => Is,
        "of" => Of,
    }
    primitive_types {
        "i8" => TypeI8,
        "i16" => TypeI16,
        "i32" => TypeI32,
        "i64" => TypeI64,
        "u8" => TypeU8,
        "u16" => TypeU16,
        "u32" => TypeU32,
        "u64" => TypeU64,
        "f32" => TypeF32,
        "f64" => TypeF64,
        "bool" => TypeBoolean,
        "char" => TypeChar,
        "string" => TypeString,
    }
    symbols {
        // Delimiters
        "(" => LParen,
        ")" => RParen,
        "{" => LBrace,
        "}" => RBrace,
        "[" => LBracket,
        "]" => RBracket,

        // Punctuation
        ";" => Semicolon,
        ":" => Colon,
        "," => Comma,
        "." => Dot,
        "?." => SafeNav,
        /// `=>` — the single canonical arm arrow for `match` / `match type` /
        /// an impl-block arm / a lambda body.
        "=>" => FatArrow,
        "@" => At,

        // Operators of several characters
        "==" => EqEq,
        /// `===` — reference identity: the same object, array or handle.
        "===" => StrictEqEq,
        /// `!==` — the negation of `===`.
        "!==" => StrictNotEq,
        "!is" => NotIs,
        "!=" => NotEq,
        "<=" => LessEq,
        ">=" => GreaterEq,
        "&&" => And,
        "||" => Or,
        "<<" => ShiftLeft,
        ">>" => ShiftRight,
        ">>>" => UShiftRight,
        "++" => PlusPlus,
        "--" => MinusMinus,
        "+=" => PlusAssign,
        "-=" => MinusAssign,
        "*=" => StarAssign,
        "/=" => SlashAssign,
        "%=" => PercentAssign,
        "&=" => AmpAssign,
        "|=" => PipeAssign,
        "^=" => CaretAssign,
        "<<=" => ShlAssign,
        ">>=" => ShrAssign,
        ">>>=" => UShrAssign,
        "&&=" => AndAssign,
        "||=" => OrAssign,
        "??=" => CoalesceAssign,
        /// `...` — the spread operator, splicing an array source's elements
        /// into an enclosing array literal (`[a, ...arr, b]`).
        "..." => DotDotDot,
        "..=" => DotDotEq,
        ".." => DotDot,
        "::" => ColonColon,
        "??" => QuestionQuestion,

        // Operators of one character
        "+" => Plus,
        "-" => Minus,
        "*" => Star,
        "/" => Slash,
        "%" => Percent,
        "=" => Assign,
        "<" => Less,
        ">" => Greater,
        "!" => Not,
        "&" => Ampersand,
        "|" => Pipe,
        "^" => Caret,
        "~" => Tilde,
        "?" => Question,
    }
}

/// The spelling of a word the table reserves, for the constants below.
const fn word(token: &Token) -> &'static str {
    token.spelling().expect("a reserved word has one spelling")
}

/// The primitive type names a caller has to compare with a text, read off the
/// table.
pub mod primitive_ty {
    use super::{word, Token};

    pub const I8: &str = word(&Token::TypeI8);
    pub const I16: &str = word(&Token::TypeI16);
    pub const I32: &str = word(&Token::TypeI32);
    pub const I64: &str = word(&Token::TypeI64);
    pub const U8: &str = word(&Token::TypeU8);
    pub const U16: &str = word(&Token::TypeU16);
    pub const U32: &str = word(&Token::TypeU32);
    pub const U64: &str = word(&Token::TypeU64);
    pub const F32: &str = word(&Token::TypeF32);
    pub const F64: &str = word(&Token::TypeF64);
    pub const BOOLEAN: &str = word(&Token::TypeBoolean);
    pub const CHAR: &str = word(&Token::TypeChar);
    pub const STRING: &str = word(&Token::TypeString);

    /// Every primitive type name, in declaration order.
    pub const ALL: &[&str] = super::PRIMITIVE_TYPES;
}

/// The keywords a caller has to write or compare with a text, read off the
/// table.
pub mod kw {
    use super::{word, Token};

    pub const LET: &str = word(&Token::Let);
    pub const VAR: &str = word(&Token::Var);
    pub const CONST: &str = word(&Token::Const);
    pub const NEW: &str = word(&Token::New);
    pub const SELF: &str = word(&Token::SelfKw);
    pub const PTR: &str = word(&Token::Ptr);
    pub const VOID: &str = word(&Token::Void);
}

/// What an import line opens with: the keyword and the space after it. A caller
/// recognising such a line reads raw source, so it needs both as one string.
pub const USE_PREFIX: &str = "use ";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenize;

    #[test]
    fn test_every_fixed_spelling_lexes_to_its_token() {
        for token in FIXED_TOKENS {
            let spelling = token.spelling().expect("a fixed token has a spelling");
            let tokens = tokenize(spelling).expect("a spelling lexes");
            assert_eq!(&tokens[0].token, token, "`{spelling}`");
            assert_eq!(tokens[1].token, Token::Eof, "`{spelling}` is one token");
        }
    }

    #[test]
    fn test_a_token_that_carries_a_value_has_no_fixed_spelling() {
        assert_eq!(Token::Identifier("fn".to_string()).spelling(), None);
        assert_eq!(Token::IntLiteral(1).spelling(), None);
        assert_eq!(Token::Eof.spelling(), None);
    }

    #[test]
    fn test_use_prefix_is_the_keyword_and_a_space() {
        assert_eq!(USE_PREFIX, format!("{} ", word(&Token::Use)));
    }
}
