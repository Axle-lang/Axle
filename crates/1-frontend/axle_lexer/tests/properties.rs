//! What the lexer promises on any input, held over every triple of a set of
//! awkward fragments: half-written literals, comments left open, characters of
//! several bytes, operators that share a prefix.

use axle_diagnostics::{SourceId, Span};

use axle_lexer::{
    escape_body, escape_string_body, scan_doc_blocks, scan_line_doc_blocks, tokenize,
    tokenize_recovering, tokenize_with_trivia, CommentForm, Quote, SpannedToken, Token,
};

const FILE: SourceId = SourceId(7);

const FRAGMENTS: [&str; 34] = [
    " ",
    "\n",
    "\r\n",
    "name",
    "fn",
    "is",
    "_",
    "0",
    "42",
    "0x",
    "0xF",
    "1.5",
    ".",
    "..",
    "!is",
    "!",
    "=",
    ">",
    "/",
    "*",
    "\"",
    "\"text\"",
    "'",
    "'c'",
    "`",
    "`a\nb`",
    "\\",
    "// line\n",
    "/// doc\n",
    "/* block */",
    "/** doc */",
    "é",
    "😀",
    "\u{feff}",
];

fn each_triple(mut check: impl FnMut(&str)) {
    for first in FRAGMENTS {
        for second in FRAGMENTS {
            for third in FRAGMENTS {
                check(&format!("{first}{second}{third}"));
            }
        }
    }
}

fn text(source: &str, span: Span) -> Option<&str> {
    source.get(span.start() as usize..span.end() as usize)
}

/// A span names a piece of the source that can be sliced: in bounds, and never
/// in the middle of a character.
#[test]
fn test_every_span_slices_the_source() {
    each_triple(|source| {
        let (tokens, errors) = tokenize_recovering(source, FILE);
        for token in &tokens {
            assert!(text(source, token.span).is_some(), "{source:?}: {token:?}");
        }
        for error in &errors {
            let refused = text(source, error.span);
            assert!(
                refused.is_some_and(|piece| !piece.is_empty()),
                "{source:?}: {error:?}"
            );
        }
    });
}

#[test]
fn test_tokens_are_in_source_order_and_never_overlap() {
    each_triple(|source| {
        let (tokens, _) = tokenize_recovering(source, FILE);
        for pair in tokens.windows(2) {
            assert!(
                pair[0].span.end() <= pair[1].span.start(),
                "{source:?}: {pair:?}"
            );
        }
    });
}

#[test]
fn test_the_stream_ends_with_one_eof_at_the_end_of_the_source() {
    each_triple(|source| {
        let (tokens, _) = tokenize_recovering(source, FILE);
        let ends: Vec<&SpannedToken> = tokens.iter().filter(|t| t.token == Token::Eof).collect();
        assert_eq!(ends.len(), 1, "{source:?}");
        assert_eq!(tokens.last(), Some(ends[0]), "{source:?}");
        assert_eq!(ends[0].span.start() as usize, source.len(), "{source:?}");
    });
}

/// The two tokens a glued `!is` is split into are built apart from the others.
#[test]
fn test_every_span_carries_the_file_it_was_read_from() {
    each_triple(|source| {
        let (tokens, errors) = tokenize_recovering(source, FILE);
        assert!(tokens.iter().all(|t| t.span.source() == FILE), "{source:?}");
        assert!(errors.iter().all(|e| e.span.source() == FILE), "{source:?}");
    });
}

/// The strict door refuses exactly what the recovering one reports.
#[test]
fn test_the_strict_and_the_recovering_doors_agree() {
    each_triple(|source| {
        let (tokens, errors) = tokenize_recovering(source, SourceId::ANONYMOUS);
        match tokenize(source) {
            Ok(strict) => {
                assert!(errors.is_empty(), "{source:?}");
                assert_eq!(strict, tokens, "{source:?}");
            }
            Err(strict) => assert_eq!(strict, errors, "{source:?}"),
        }
    });
}

/// Nothing of an accepted source is lost: what no token and no comment covers is
/// white space, after the byte order mark a file may start with.
#[test]
fn test_tokens_and_comments_cover_all_but_the_white_space() {
    each_triple(|source| {
        let Ok(lexed) = tokenize_with_trivia(source) else {
            return;
        };
        let mut bytes = source.as_bytes().to_vec();
        if source.starts_with('\u{feff}') {
            bytes[..'\u{feff}'.len_utf8()].fill(b' ');
        }
        let tokens = lexed.tokens.iter().map(|t| t.span);
        for span in tokens.chain(lexed.comments.iter().map(|c| c.span)) {
            bytes[span.start() as usize..span.end() as usize].fill(b' ');
        }
        assert!(
            bytes.iter().all(u8::is_ascii_whitespace),
            "{source:?}: {lexed:?}"
        );
    });
}

/// The documentation scanners read the text by themselves: where they see a
/// block, the lexer has to see a comment.
#[test]
fn test_the_doc_scanners_see_comments_where_the_lexer_does() {
    each_triple(|source| {
        let Ok(lexed) = tokenize_with_trivia(source) else {
            return;
        };
        let starts_a = |form: CommentForm, at: usize| {
            lexed
                .comments
                .iter()
                .any(|c| c.form == form && c.span.start() as usize == at)
        };
        for block in scan_doc_blocks(source) {
            assert!(starts_a(CommentForm::Block, block.start), "{source:?}");
        }
        for run in scan_line_doc_blocks(source) {
            assert!(starts_a(CommentForm::Doc, run.start), "{source:?}");
        }
    });
}

/// Characters a literal must escape, beside some it must leave alone.
const LITERAL_CHARACTERS: [char; 13] = [
    '"', '\'', '`', '\\', '\n', '\t', '\r', '\0', 'n', 'u', '{', '$', '😀',
];

#[test]
fn test_an_escaped_string_reads_back_as_itself() {
    for first in LITERAL_CHARACTERS {
        for second in LITERAL_CHARACTERS {
            for third in LITERAL_CHARACTERS {
                let body: String = [first, second, third].iter().collect();
                let source = format!("\"{}\"", escape_string_body(&body));
                let tokens = tokenize(&source).expect("an escaped body lexes");
                assert_eq!(
                    tokens[0].token,
                    Token::StringLiteral(body.as_str().into()),
                    "{source}"
                );
            }
        }
    }
}

#[test]
fn test_an_escaped_char_reads_back_as_itself() {
    for character in LITERAL_CHARACTERS {
        let source = format!("'{}'", escape_body(&character.to_string(), Quote::Single));
        let tokens = tokenize(&source).expect("an escaped character lexes");
        assert_eq!(tokens[0].token, Token::CharLiteral(character), "{source}");
    }
}

/// One refused character costs itself and nothing around it.
#[test]
fn test_a_refused_character_leaves_its_neighbours() {
    for refused in ["#", "$", "\\", "é", "\u{feff}", "\0"] {
        let source = format!("let a {refused} = 1;");
        let (tokens, errors) = tokenize_recovering(&source, FILE);
        let clean = tokenize("let a = 1;").expect("the neighbours lex");
        assert_eq!(errors.len(), 1, "{source:?}: {errors:?}");
        assert_eq!(text(&source, errors[0].span), Some(refused));
        assert!(tokens
            .iter()
            .map(|t| &t.token)
            .eq(clean.iter().map(|t| &t.token)));
    }
}

/// A number no type can hold is refused under every radix, and never read as
/// another number.
#[test]
fn test_a_number_past_the_widest_type_is_refused_whole() {
    let past_the_widest = [
        "18446744073709551616".to_string(),
        "0x1_0000_0000_0000_0000".to_string(),
        format!("0b1{}", "0".repeat(64)),
        "0o2000000000000000000000".to_string(),
        "9".repeat(200),
        format!("{}.0", "9".repeat(400)),
    ];
    for number in past_the_widest {
        let (tokens, errors) = tokenize_recovering(&number, FILE);
        assert_eq!(tokens.len(), 1, "only the end is left: {number}");
        assert_eq!(errors.len(), 1, "{number}");
        assert_eq!(text(&number, errors[0].span), Some(number.as_str()));
        assert!(
            errors[0].message.contains("out of range"),
            "{:?}",
            errors[0]
        );
    }
}
