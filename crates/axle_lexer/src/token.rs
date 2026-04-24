use logos::Logos;

/// All token types for the Axle language.
/// Covers 80+ keywords, operators, literals, and punctuation.
#[derive(Logos, Debug, Clone, PartialEq)]
#[logos(skip r"[ \t\r\n]+")]
#[logos(skip r"//[^\n]*")]
#[logos(skip r"/\*([^*]|\*[^/])*\*/")]
pub enum Token {
    // === KEYWORDS: DECLARATIONS ===
    #[token("fn")]
    Fn,
    #[token("const")]
    Const,
    #[token("let")]
    Let,
    #[token("class")]
    Class,
    #[token("struct")]
    Struct,
    #[token("interface")]
    Interface,
    #[token("enum")]
    Enum,
    #[token("type")]
    TypeAlias,

    // === KEYWORDS: CONTROL FLOW ===
    #[token("if")]
    If,
    #[token("else")]
    Else,
    #[token("for")]
    For,
    #[token("while")]
    While,
    #[token("do")]
    Do,
    #[token("switch")]
    Switch,
    #[token("case")]
    Case,
    #[token("default")]
    Default,
    #[token("match")]
    Match,
    #[token("break")]
    Break,
    #[token("continue")]
    Continue,
    #[token("return")]
    Return,

    // === KEYWORDS: LITERALS & TYPES ===
    #[token("true")]
    True,
    #[token("false")]
    False,
    #[token("null")]
    Null,
    #[token("void")]
    Void,

    // === KEYWORDS: QUALIFIERS ===
    #[token("static")]
    Static,
    #[token("inline")]
    Inline,
    #[token("abstract")]
    Abstract,
    #[token("mut")]
    Mut,
    #[token("own")]
    Own,
    #[token("native")]
    Native,

    // === KEYWORDS: VISIBILITY ===
    #[token("public")]
    Public,
    #[token("private")]
    Private,
    #[token("protected")]
    Protected,

    // === KEYWORDS: OOP ===
    #[token("new")]
    New,
    #[token("this")]
    This,
    #[token("super")]
    Super,
    #[token("extends")]
    Extends,
    #[token("implements")]
    Implements,
    #[token("impl")]
    Impl,
    #[token("constructor")]
    Constructor,

    // === KEYWORDS: MEMORY ===
    #[token("malloc")]
    Malloc,
    #[token("free")]
    Free,
    #[token("defer")]
    Defer,
    #[token("unset")]
    Unset,
    #[token("ptr")]
    Ptr,

    // === KEYWORDS: CONCURRENCY ===
    #[token("spawn")]
    Spawn,
    #[token("async")]
    Async,
    #[token("await")]
    Await,
    #[token("shared")]
    Shared,
    #[token("volatile")]
    Volatile,
    #[token("final")]
    Final,
    #[token("synchronized")]
    Synchronized,

    // === KEYWORDS: EXCEPTIONS ===
    #[token("try")]
    Try,
    #[token("catch")]
    Catch,
    #[token("throw")]
    Throw,
    #[token("throws")]
    Throws,
    #[token("finally")]
    Finally,

    // === KEYWORDS: MODULES ===
    #[token("import")]
    Import,
    #[token("export")]
    Export,
    #[token("from")]
    From,
    /// Rust-style `use a::b::c;` / `use a::b::{X, Y as Z};` directive.
    /// Coexists with `import { X } from "a/b";` during the migration
    /// described in `.claude/audit/AXLE_IMPORTS_MIGRATION_ROADMAP.md`.
    #[token("use")]
    Use,

    // === KEYWORDS: MISC ===
    #[token("as")]
    As,
    #[token("is")]
    Is,
    #[token("auto")]
    Auto,
    #[token("of")]
    Of,
    #[token("in")]
    In,

    // === PRIMITIVE TYPES (Axle low-level) ===
    #[token("i8")]
    TypeI8,
    #[token("i16")]
    TypeI16,
    #[token("i32")]
    TypeI32,
    #[token("i64")]
    TypeI64,
    #[token("f32")]
    TypeF32,
    #[token("f64")]
    TypeF64,
    #[token("boolean")]
    TypeBoolean,
    #[token("char")]
    TypeChar,
    #[token("string")]
    TypeString,

    // === DELIMITERS ===
    #[token("(")]
    LParen,
    #[token(")")]
    RParen,
    #[token("{")]
    LBrace,
    #[token("}")]
    RBrace,
    #[token("[")]
    LBracket,
    #[token("]")]
    RBracket,

    // === PUNCTUATION ===
    #[token(";")]
    Semicolon,
    #[token(":")]
    Colon,
    #[token(",")]
    Comma,
    #[token(".")]
    Dot,
    #[token("?.")]
    SafeNav,
    #[token("=>")]
    FatArrow,
    #[token("->")]
    Arrow,
    #[token("@")]
    At,

    // === MULTI-CHAR OPERATORS (must come before single-char) ===
    #[token("==")]
    EqEq,
    #[token("!is")]
    NotIs,
    #[token("!=")]
    NotEq,
    #[token("<=")]
    LessEq,
    #[token(">=")]
    GreaterEq,
    #[token("&&")]
    And,
    #[token("||")]
    Or,
    #[token("<<")]
    ShiftLeft,
    #[token(">>")]
    ShiftRight,
    #[token("++")]
    PlusPlus,
    #[token("--")]
    MinusMinus,
    #[token("+=")]
    PlusAssign,
    #[token("-=")]
    MinusAssign,
    #[token("*=")]
    StarAssign,
    #[token("/=")]
    SlashAssign,
    #[token("%=")]
    PercentAssign,
    #[token("..=")]
    DotDotEq,
    #[token("..")]
    DotDot,
    #[token("::")]
    ColonColon,

    // === SINGLE-CHAR OPERATORS ===
    #[token("+")]
    Plus,
    #[token("-")]
    Minus,
    #[token("*")]
    Star,
    #[token("/")]
    Slash,
    #[token("%")]
    Percent,
    #[token("=")]
    Assign,
    #[token("<")]
    Less,
    #[token(">")]
    Greater,
    #[token("!")]
    Not,
    #[token("&")]
    Ampersand,
    #[token("|")]
    Pipe,
    #[token("^")]
    Caret,
    #[token("~")]
    Tilde,
    #[token("?")]
    Question,

    // === LITERALS ===
    #[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", crate::literals::parse_int_hex)]
    #[regex(r"0[bB][01][01_]*", crate::literals::parse_int_bin)]
    #[regex(r"0[oO][0-7][0-7_]*", crate::literals::parse_int_oct)]
    #[regex(r"[0-9][0-9_]*", crate::literals::parse_int_dec)]
    IntLiteral(i64),

    #[regex(
        r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?",
        crate::literals::parse_float
    )]
    FloatLiteral(f64),

    #[regex(r#""([^"\\]|\\.)*""#, crate::literals::parse_string)]
    StringLiteral(String),

    #[regex(r"'([^'\\]|\\.)'", crate::literals::parse_char)]
    CharLiteral(char),

    // === DOC COMMENTS ===
    #[regex(r"///[^\n]*", crate::literals::parse_doc_comment)]
    DocComment(String),

    // === IDENTIFIERS ===
    #[regex(r"[a-zA-Z_][a-zA-Z0-9_]*", |lex| lex.slice().to_string(), priority = 1)]
    Identifier(String),

    // === SPECIAL ===
    Eof,
}

impl std::fmt::Display for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Literals: show their values
            Token::Identifier(s) => write!(f, "'{}'", s),
            Token::IntLiteral(n) => write!(f, "{}", n),
            Token::FloatLiteral(n) => write!(f, "{}", n),
            Token::StringLiteral(s) => write!(f, "\"{}\"", s.escape_default()),
            Token::CharLiteral(c) => write!(f, "'{}'", c.escape_default()),
            Token::DocComment(s) => write!(f, "///{}", s),

            // Special
            Token::Eof => write!(f, "EOF"),

            // Everything else: debug representation
            other => write!(f, "{:?}", other),
        }
    }
}
