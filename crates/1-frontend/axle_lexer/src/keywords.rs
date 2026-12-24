//! What a name may be: the reserved words it may not take, and the shape it
//! must have.

pub use crate::token::KEYWORDS;

/// `true` when `s` has the shape of an Axle identifier: a leading ASCII
/// letter or `_`, then ASCII alphanumerics / `_`. A reserved word has that
/// shape too: a caller that must refuse one also looks in [`KEYWORDS`].
pub fn is_identifier(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_ascii_digit()) && !s.is_empty() && s.bytes().all(continues_name)
}

/// Whether a name may go on with `byte`.
pub(crate) fn continues_name(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn test_no_duplicate_keywords() {
        for (i, a) in KEYWORDS.iter().enumerate() {
            for b in &KEYWORDS[i + 1..] {
                assert_ne!(a, b, "KEYWORDS contains a duplicate entry `{a}`");
            }
        }
    }
}
