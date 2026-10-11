use logos::Logos;

use crate::literals;

/// All token types for the Axle language.
/// Covers 80+ keywords, operators, literals, and punctuation.
#[derive(Logos, Debug, Clone, PartialEq)]
#[logos(skip r"[ \t\r\n]+")]
#[logos(skip(r"//[^\n]*", allow_greedy = true))]
// Block comments `/* … */`, including `/** … */` with star runs, `**/` closers
// and `/**/`. The non-nested C grammar `/\*[^*]*\*+([^/*][^*]*\*+)*/` handles
// those; a naive `(\*[^/])*` chokes on a `**/` closer.
#[logos(skip r"/\*[^*]*\*+([^/*][^*]*\*+)*/")]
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
    /// `trait Name { … }` — the named, open capability contract
    /// (structural by default; `: Trait` opts into a checked impl).
    #[token("trait")]
    Trait,
    #[token("enum")]
    Enum,
    #[token("type")]
    TypeAlias,
    #[token("exception")]
    Exception,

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
    #[token("mut")]
    Mut,
    #[token("own")]
    Own,
    /// `extern "C"` — the C-boundary marker. On a body-less `fn` it
    /// imports a foreign symbol, on a `fn` with a body it exports one,
    /// on a `struct` / `class` it freezes the layout to C's, and in type
    /// position it spells a thin C function pointer. The ABI string that
    /// follows is part of the grammar, not of this token.
    #[token("extern")]
    Extern,
    /// `dyn Trait` — the runtime (vtable + boxed) trait-object type
    /// modifier, as opposed to a static `<T: Trait>` bound.
    #[token("dyn")]
    Dyn,

    // === KEYWORDS: VISIBILITY ===
    /// The visibility keyword. On a top-level item it exports across the
    /// crate boundary; on a field it is the public marker. It is the only
    /// one: the rung is read out of the `pub(…)` parentheses, and
    /// `public` / `private` / `protected` carry no token — they lex as
    /// ordinary identifiers.
    #[token("pub")]
    Pub,

    // === KEYWORDS: OOP ===
    #[token("new")]
    New,
    #[token("self")]
    SelfKw,
    #[token("super")]
    Super,
    #[token("constructor")]
    Constructor,
    /// Reserved class-member name introducing the user destructor —
    /// `drop() { … }`. The symmetric closing counterpart of
    /// `constructor`; the compiler still synthesises field-cleanup, this
    /// body runs first.
    #[token("drop")]
    Drop,

    // === KEYWORDS: MEMORY ===
    #[token("malloc")]
    Malloc,
    #[token("free")]
    Free,
    #[token("defer")]
    Defer,
    /// `sizeof<T>()` — the byte size of a type, as a compile-time
    /// constant. A keyword rather than a library function because it
    /// takes a *type* where a function takes a value.
    #[token("sizeof")]
    SizeOf,
    /// `offsetof(T, field)` — the byte offset of a field within a type
    /// whose layout is promised. Same reason as [`Self::SizeOf`], plus a
    /// field *name* in a position no expression could occupy.
    #[token("offsetof")]
    OffsetOf,
    #[token("ptr")]
    Ptr,
    #[token("unsafe")]
    Unsafe,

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
    #[token("readonly")]
    Readonly,
    #[token("synchronized")]
    Synchronized,

    // === KEYWORDS: EXCEPTIONS ===
    #[token("try")]
    Try,
    #[token("catch")]
    Catch,
    #[token("throw")]
    Throw,
    #[token("finally")]
    Finally,

    // === KEYWORDS: MODULES ===
    /// Rust-style `use a::b::c;` / `use a::b::{X, Y as Z};` directive.
    #[token("use")]
    Use,

    // === KEYWORDS: MISC ===
    #[token("as")]
    As,
    #[token("is")]
    Is,
    #[token("of")]
    Of,

    // === PRIMITIVE TYPES (Axle low-level) ===
    #[token("i8")]
    TypeI8,
    #[token("i16")]
    TypeI16,
    #[token("i32")]
    TypeI32,
    #[token("i64")]
    TypeI64,
    #[token("u8")]
    TypeU8,
    #[token("u16")]
    TypeU16,
    #[token("u32")]
    TypeU32,
    #[token("u64")]
    TypeU64,
    #[token("f32")]
    TypeF32,
    #[token("f64")]
    TypeF64,
    #[token("bool")]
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
    /// `=>` — the single canonical arm arrow for `match` / `match type` /
    /// a trait `impl Self` table / a lambda body.
    #[token("=>")]
    FatArrow,
    #[token("@")]
    At,

    // === MULTI-CHAR OPERATORS (must come before single-char) ===
    #[token("==")]
    EqEq,
    /// `===` — the strict spelling of equality: it compares the *content* of
    /// two `string`s and refuses every other operand type.
    #[token("===")]
    StrictEqEq,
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
    // `>>>` is logical (zero-fill) right shift. Logos builds a
    // longest-match DFA, so `>>>` wins over `>>` wins over `>`
    // independently of declaration order — `a >>> b`, `a >> b`, and a
    // generic close `ArrayList<i64>>` each lex to the maximal token.
    #[token(">>>")]
    UShiftRight,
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
    #[token("&=")]
    AmpAssign,
    #[token("|=")]
    PipeAssign,
    #[token("^=")]
    CaretAssign,
    #[token("<<=")]
    ShlAssign,
    #[token(">>=")]
    ShrAssign,
    #[token(">>>=")]
    UShrAssign,
    #[token("&&=")]
    AndAssign,
    #[token("||=")]
    OrAssign,
    #[token("??=")]
    CoalesceAssign,
    /// `...` — the spread operator, splicing an array source's elements
    /// into an enclosing array literal (`[a, ...arr, b]`). Logos builds a
    /// longest-match DFA, so `...` wins over `..=` wins over `..`
    /// independently of declaration order.
    #[token("...")]
    DotDotDot,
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
    #[token("??")]
    QuestionQuestion,

    // === LITERALS ===
    #[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", crate::literals::parse_int_hex)]
    #[regex(r"0[bB][01][01_]*", crate::literals::parse_int_bin)]
    #[regex(r"0[oO][0-7][0-7_]*", crate::literals::parse_int_oct)]
    #[regex(r"[0-9][0-9_]*", crate::literals::parse_int_dec)]
    IntLiteral(i128),

    #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", literals::parse_float)]
    FloatLiteral(f64),

    // Two delimiters lex to the same `StringLiteral`: the classic
    // double-quote form and the TS-style backtick template form. Both feed
    // the same `${…}` interpolation engine in the parser; the backtick form
    // additionally spans newlines, so a multi-line template keeps its breaks.
    #[regex(r#""([^"\\]|\\.)*""#, crate::literals::parse_string)]
    #[regex(r"`([^`\\]|\\.)*`", crate::literals::parse_string)]
    StringLiteral(String),

    #[regex(r"'([^'\\]|\\.)'", crate::literals::parse_char)]
    CharLiteral(char),

    // === DOC COMMENTS ===
    #[regex(r"///[^\n]*", crate::literals::parse_doc_comment, allow_greedy = true)]
    DocComment(String),

    // === IDENTIFIERS ===
    #[regex(r"[a-zA-Z_][a-zA-Z0-9_]*", |lex| lex.slice().to_string(), priority = 1)]
    Identifier(String),

    // === SPECIAL ===
    Eof,
}

/// Canonical Axle primitive-type spellings. Mirrors the logos
/// `#[token("i8")] TypeI8` / `#[token("i32")] TypeI32` / … rules
/// above. Used by the parser's SIMD-sugar decoder
/// (`parse_simd_sugar`) which receives an identifier like
/// `"i8x16"`, splits on `x`, and matches the lane half against
/// these — without referencing the spelling there'd be two copies
/// of `"i8"` that drift independently.
pub mod primitive_ty {
    pub const I8: &str = "i8";
    pub const I16: &str = "i16";
    pub const I32: &str = "i32";
    pub const I64: &str = "i64";
    pub const U8: &str = "u8";
    pub const U16: &str = "u16";
    pub const U32: &str = "u32";
    pub const U64: &str = "u64";
    pub const F32: &str = "f32";
    pub const F64: &str = "f64";
    pub const BOOLEAN: &str = "bool";
    pub const CHAR: &str = "char";
    pub const STRING: &str = "string";

    /// Every primitive type spelling, in declaration order — for callers
    /// (e.g. the LSP's type-name completion) that enumerate the set rather
    /// than match one name. `void` is a separate keyword ([`super::kw::VOID`])
    /// and is added by callers that accept it in type position.
    pub const ALL: &[&str] = &[
        I8, I16, I32, I64, U8, U16, U32, U64, F32, F64, BOOLEAN, CHAR, STRING,
    ];
}

/// Canonical Axle keyword spellings.
///
/// The logos `#[token("…")]` attributes above are the lexer's
/// matching rules and accept only literal strings, but downstream
/// callers (parser keyword-as-identifier coercion in
/// `parser::cursor::expect_identifier`, sema's
/// `is_reserved_keyword` checks, error rendering, …) need the
/// same spelling without re-typing the literal at every site. Each
/// constant here mirrors one logos rule above — adding a new
/// keyword adds one `#[token(…)] Variant,` line + one `pub const`
/// here. A mismatch is caught by the tests at the bottom of this
/// module.
pub mod kw {
    pub const LET: &str = "let";
    pub const MUT: &str = "mut";
    pub const CONST: &str = "const";
    pub const USE: &str = "use";
    pub const NEW: &str = "new";
    pub const SELF: &str = "self";
    pub const SUPER: &str = "super";
    pub const PTR: &str = "ptr";
    pub const SHARED: &str = "shared";
    pub const VOLATILE: &str = "volatile";
    pub const UNSAFE: &str = "unsafe";
    pub const READONLY: &str = "readonly";
    /// The `void` return-type spelling. Not a value type — it appears only
    /// in return position — so it lives here rather than in `primitive_ty`,
    /// but completion offers it alongside the primitives in type position.
    pub const VOID: &str = "void";
}

/// The `use` keyword together with the space that must follow it — the prefix
/// an import line opens with.
///
/// A caller recognising an import line reads raw source, so it needs the
/// keyword and its separator as one string; the keyword's own spelling stays
/// [`kw::USE`], and the test at the bottom of this module holds the two in
/// step.
pub const USE_PREFIX: &str = "use ";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenize;

    /// Lex `src`, asserting it is exactly one real token (ignoring the
    /// trailing `Eof`), and return it.
    fn single(src: &str) -> Token {
        let toks = tokenize(src).expect("lex");
        let real: Vec<Token> = toks
            .into_iter()
            .map(|t| t.token)
            .filter(|t| *t != Token::Eof)
            .collect();
        assert_eq!(
            real.len(),
            1,
            "`{src}` did not lex to a single token: {real:?}"
        );
        real[0].clone()
    }

    /// Each `kw::` const must lex to its keyword token — the guard the
    /// module doc promises, so a `#[token("…")]` rename that forgets the
    /// mirror const (or vice-versa) fails here instead of silently drifting.
    #[test]
    fn kw_consts_lex_to_their_token() {
        assert_eq!(single(kw::LET), Token::Let);
        assert_eq!(single(kw::MUT), Token::Mut);
        assert_eq!(single(kw::VOID), Token::Void);
        assert_eq!(single(kw::CONST), Token::Const);
        assert_eq!(single(kw::USE), Token::Use);
        assert_eq!(single(kw::NEW), Token::New);
        assert_eq!(single(kw::SELF), Token::SelfKw);
        assert_eq!(single(kw::SUPER), Token::Super);
        assert_eq!(single(kw::PTR), Token::Ptr);
        assert_eq!(single(kw::SHARED), Token::Shared);
        assert_eq!(single(kw::VOLATILE), Token::Volatile);
        assert_eq!(single(kw::UNSAFE), Token::Unsafe);
        assert_eq!(single(kw::READONLY), Token::Readonly);
    }

    /// `USE_PREFIX` must be exactly `kw::USE` followed by one space — the two
    /// constants name the same keyword, so a rename of one that misses the
    /// other has to fail here.
    #[test]
    fn test_use_prefix_is_kw_use_plus_a_space() {
        assert_eq!(USE_PREFIX, format!("{} ", kw::USE));
    }

    /// Each `primitive_ty::` const must lex to its type token.
    #[test]
    fn primitive_ty_consts_lex_to_their_token() {
        assert_eq!(single(primitive_ty::I8), Token::TypeI8);
        assert_eq!(single(primitive_ty::I16), Token::TypeI16);
        assert_eq!(single(primitive_ty::I32), Token::TypeI32);
        assert_eq!(single(primitive_ty::I64), Token::TypeI64);
        assert_eq!(single(primitive_ty::F32), Token::TypeF32);
        assert_eq!(single(primitive_ty::F64), Token::TypeF64);
        assert_eq!(single(primitive_ty::BOOLEAN), Token::TypeBoolean);
        assert_eq!(single(primitive_ty::CHAR), Token::TypeChar);
        assert_eq!(single(primitive_ty::STRING), Token::TypeString);
    }
}
