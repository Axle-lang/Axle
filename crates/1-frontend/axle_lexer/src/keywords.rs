//! Keyword spellings + the identifier-shape predicate.
//!
//! The lexer's own matching is the logos `#[token("…")]` rules in
//! [`crate::token`]; this module is their *enumerable* mirror — the
//! single source of truth for any consumer that needs the keyword list
//! (LSP completion) or to validate an identifier (rename). Keeping it
//! here, not inline in `token.rs`, keeps that file focused on the token
//! enum itself.

/// Every reserved word spelling, as a flat list for tooling that must
/// enumerate the set (LSP completion, identifier-collision checks). A
/// word here cannot name a variable, function, field, or type — the
/// lexer matches it as its own token, never as `Identifier`.
///
/// Each entry mirrors one logos `#[token("…")]` rule in [`crate::token`]
/// (keyword tokens **and** the primitive-type spellings, which are
/// equally reserved). `test_keywords_lex_as_non_identifiers` feeds each
/// entry to the lexer so a renamed / removed keyword breaks the build
/// instead of drifting from the grammar;
/// `test_reserved_words_are_listed` locks the reverse direction for the
/// words tooling most often forgets.
pub const KEYWORDS: &[&str] = &[
    // Declarations
    "fn",
    "const",
    "let",
    "class",
    "struct",
    "trait",
    "enum",
    "type",
    "exception",
    // Control flow
    "if",
    "else",
    "for",
    "while",
    "do",
    "match",
    "break",
    "continue",
    "return",
    // Literals
    "true",
    "false",
    "null",
    "void",
    // Qualifiers
    "static",
    "inline",
    "mut",
    "own",
    "extern",
    "dyn",
    // Visibility
    "pub",
    // OOP
    "new",
    "self",
    "super",
    "constructor",
    "drop",
    // Memory
    "malloc",
    "free",
    "sizeof",
    "offsetof",
    "defer",
    "ptr",
    "unsafe",
    // Concurrency
    "spawn",
    "async",
    "await",
    "shared",
    "volatile",
    "readonly",
    "synchronized",
    // Exceptions
    "try",
    "catch",
    "throw",
    "finally",
    // Modules
    "use",
    // Misc
    "as",
    "is",
    "of",
    // Primitive types
    "i8",
    "i16",
    "i32",
    "i64",
    "u8",
    "u16",
    "u32",
    "u64",
    "f32",
    "f64",
    "bool",
    "char",
    "string",
];

/// `true` when `s` has the shape of an Axle identifier: a leading ASCII
/// letter or `_`, then ASCII alphanumerics / `_`. Mirrors the logos
/// `Identifier` regex `[a-zA-Z_][a-zA-Z0-9_]*`. Keywords pass this shape
/// check (they are lexed specially, not by shape) — callers that must
/// also exclude keywords test against [`KEYWORDS`] separately.
pub fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Token;

    #[test]
    fn test_is_identifier_accepts_valid_shapes() {
        assert!(is_identifier("foo"));
        assert!(is_identifier("_bar9"));
        assert!(is_identifier("CamelCase"));
    }

    #[test]
    fn test_is_identifier_rejects_invalid_shapes() {
        // Empty, digit-leading, non-ident punctuation, and a non-ASCII
        // tail char all fail the `[a-zA-Z_][a-zA-Z0-9_]*` shape.
        assert!(!is_identifier(""));
        assert!(!is_identifier("9lives"));
        assert!(!is_identifier("a-b"));
        assert!(!is_identifier("café"));
    }

    #[test]
    fn test_keywords_lex_as_non_identifiers() {
        for kw in KEYWORDS {
            let toks = crate::tokenize(kw).expect("keyword must lex");
            assert!(
                !matches!(toks[0].token, Token::Identifier(_)),
                "KEYWORDS entry `{kw}` lexed as an identifier — drifted from the grammar"
            );
        }
    }

    #[test]
    fn test_reserved_words_are_listed() {
        // Reverse direction of the test above: a word the lexer reserves
        // must appear in `KEYWORDS`, or tooling (LSP, rename) would let
        // it name an identifier. Covers the spellings most easily
        // forgotten — qualifiers, OOP members, primitive types.
        const MUST_BE_RESERVED: &[&str] = &[
            "type",
            "exception",
            "void",
            "inline",
            "extern",
            "pub",
            "super",
            "constructor",
            "drop",
            "malloc",
            "free",
            "ptr",
            "volatile",
            "synchronized",
            "as",
            "is",
            "bool",
            "char",
            "string",
            "i32",
            "i64",
            "u8",
            "u32",
            "u64",
            "f64",
        ];
        for word in MUST_BE_RESERVED {
            assert!(
                KEYWORDS.contains(word),
                "reserved word `{word}` is missing from KEYWORDS — tooling would treat it as an identifier"
            );
            // And it must genuinely lex as a non-identifier token.
            let toks = crate::tokenize(word).expect("reserved word must lex");
            assert!(
                !matches!(toks[0].token, Token::Identifier(_)),
                "`{word}` is listed as reserved but lexes as an identifier"
            );
        }
    }

    #[test]
    fn test_no_duplicate_keywords() {
        for (i, a) in KEYWORDS.iter().enumerate() {
            for b in &KEYWORDS[i + 1..] {
                assert_ne!(a, b, "KEYWORDS contains a duplicate entry `{a}`");
            }
        }
    }
}
