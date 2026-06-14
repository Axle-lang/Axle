//! Keyword spellings + the identifier-shape predicate.
//!
//! The lexer's own matching is the logos `#[token("…")]` rules in
//! [`crate::token`]; this module is their *enumerable* mirror — the
//! single source of truth for any consumer that needs the keyword list
//! (LSP completion) or to validate an identifier (rename). Keeping it
//! here, not inline in `token.rs`, keeps that file focused on the token
//! enum itself.

/// Every user-facing keyword spelling, as a flat list for tooling that
/// must enumerate the set (LSP completion, identifier-collision checks).
///
/// Each entry mirrors one logos `#[token("…")]` rule in [`crate::token`].
/// `test_keywords_lex_as_non_identifiers` feeds each entry to the lexer
/// so a renamed / removed keyword breaks the build instead of drifting
/// from the grammar.
pub const KEYWORDS: &[&str] = &[
    "let",
    "const",
    "fn",
    "return",
    "if",
    "else",
    "while",
    "do",
    "for",
    "of",
    "break",
    "continue",
    "class",
    "struct",
    "enum",
    "interface",
    "extends",
    "implements",
    "throw",
    "throws",
    "try",
    "catch",
    "finally",
    "new",
    "null",
    "true",
    "false",
    "this",
    "async",
    "await",
    "spawn",
    "match",
    "mut",
    "own",
    "shared",
    "public",
    "private",
    "protected",
    "static",
    "abstract",
    "readonly",
    "unsafe",
    "use",
    "defer",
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
}
