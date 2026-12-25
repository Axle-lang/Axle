//! What the lexer refuses: one mistake earns one error, on the bytes that are
//! wrong, in words that say what to write.

use axle_diagnostics::SourceId;

use axle_lexer::{tokenize_recovering, LexError, Token};

/// The one error of `source`, with the text it underlines.
fn only_error(source: &str) -> (LexError, &str) {
    let (_, mut errors) = tokenize_recovering(source, SourceId::ANONYMOUS);
    assert_eq!(errors.len(), 1, "{source:?}: {errors:?}");
    let error = errors.remove(0);
    let refused = &source[error.span.start() as usize..error.span.end() as usize];
    (error, refused)
}

/// `source` earns one error, on `refused`, whose message holds `says`.
#[track_caller]
fn assert_refused(source: &str, refused: &str, says: &str) {
    let (error, underlined) = only_error(source);
    assert_eq!(underlined, refused, "{source:?}: {error:?}");
    assert!(error.message.contains(says), "{source:?}: {error:?}");
}

fn tokens_of(source: &str) -> Vec<Token> {
    let (tokens, _) = tokenize_recovering(source, SourceId::ANONYMOUS);
    tokens.into_iter().map(|t| t.token).collect()
}

#[test]
fn test_an_unclosed_string_is_refused_on_its_own_line() {
    let source = "let s = \"abc;\nlet t = \"def\";\nlet u = 3;";
    assert_refused(source, "\"abc;", "never closed");
}

/// The lines after the mistake are read as they were written.
#[test]
fn test_an_unclosed_string_leaves_the_next_lines_alone() {
    let clean = tokens_of("let t = \"def\";\nlet u = 3;");
    let broken = tokens_of("let s = \"abc;\nlet t = \"def\";\nlet u = 3;");
    assert!(broken.ends_with(&clean), "{broken:?}");
}

#[test]
fn test_an_unclosed_string_stops_before_a_windows_line_end() {
    assert_refused("let s = \"abc\r\nlet t = 1;", "\"abc", "never closed");
}

#[test]
fn test_an_unclosed_template_is_refused_on_its_opener() {
    assert_refused("let s = `abc;\nlet t = 1;", "`", "never closed");
}

#[test]
fn test_an_unclosed_block_comment_is_refused_on_its_opener() {
    assert_refused("let a = 1; /* open\nlet b = 2;", "/*", "never closed");
    assert_refused("/** open", "/*", "never closed");
    assert_refused("/*/", "/*", "never closed");
}

#[test]
fn test_a_char_that_holds_no_character_is_refused() {
    assert_refused("let c = '';", "''", "holds no character");
}

#[test]
fn test_a_char_that_holds_several_characters_is_refused_whole() {
    assert_refused("let c = 'ab';", "'ab'", "exactly one character");
    assert_refused(r"let c = '\n\n';", r"'\n\n'", "exactly one character");
}

#[test]
fn test_an_unclosed_char_is_refused_on_its_own_line() {
    assert_refused("let c = 'a;\nlet d = 1;", "'a;", "never closed");
}

#[test]
fn test_an_unknown_escape_is_refused_on_the_escape_alone() {
    assert_refused(r#"let s = "a long \q text";"#, r"\q", r"`\\`");
    assert_refused(r"let s = `a \d b`;", r"\d", r"`\\`");
    assert_refused(r"let c = '\q';", r"\q", r"`\\`");
}

#[test]
fn test_a_quote_that_needs_no_escape_is_refused_escaped() {
    assert_refused(r#"let s = "it\'s";"#, r"\'", "without the backslash");
}

#[test]
fn test_a_malformed_unicode_escape_is_refused_on_the_escape_alone() {
    let malformed = [r"\u{zz}", r"\u{}", r"\u{+41}", r"\u{110000}", r"\u{D800}"];
    for escape in malformed {
        assert_refused(&format!("\"text {escape} more\""), escape, "Unicode");
        assert_refused(&format!("'{escape}'"), escape, "Unicode");
    }
    assert_refused(r#""text \u41""#, r"\u", "Unicode");
}

#[test]
fn test_a_hole_nothing_closes_is_refused_on_its_opener() {
    assert_refused(r#"let s = "a ${x b";"#, "${", "no closing `}`");
    assert_refused("let s = `a ${ {x} b`;", "${", "no closing `}`");
}

#[test]
fn test_a_number_run_into_letters_is_refused_whole() {
    assert_refused(
        "let a = 123abc;",
        "123abc",
        "a name cannot start with a digit",
    );
    assert_refused("let a = 1.5f;", "1.5f", "a name cannot start with a digit");
}

#[test]
fn test_an_exponent_without_a_point_says_what_to_write() {
    assert_refused("let a = 1e10;", "1e10", "`1.0e10`");
    assert_refused("let a = 12E3;", "12E3", "`12.0E3`");
}

#[test]
fn test_a_digit_outside_its_radix_is_refused_with_the_digits_allowed() {
    assert_refused("let a = 0b12;", "0b12", "binary");
    assert_refused("let a = 0o79;", "0o79", "octal");
    assert_refused("let a = 0xZZ;", "0xZZ", "hexadecimal");
    assert_refused("let a = 0x;", "0x", "hexadecimal");
}

#[test]
fn test_a_character_that_does_not_print_is_named_by_its_code() {
    assert_refused("let a\u{a0}= 1;", "\u{a0}", "U+00A0");
    assert_refused("let a = \u{feff}1;", "\u{feff}", "U+FEFF");
}

#[test]
fn test_an_accented_letter_says_what_a_name_may_hold() {
    assert_refused("let é = 1;", "é", "`a` to `z`");
}
