//! `tokenize_with_trivia`: comment spans come from the lexer's own rules, so
//! a string form the lexer knows can never be misread as a comment.

use axle_lexer::{tokenize, tokenize_with_trivia, CommentForm};

fn comment_texts(source: &str) -> Vec<(CommentForm, String)> {
    tokenize_with_trivia(source)
        .expect("source lexes")
        .comments
        .iter()
        .map(|c| {
            let text = source[c.span.start() as usize..c.span.end() as usize].to_string();
            (c.form, text)
        })
        .collect()
}

#[test]
fn test_trivia_template_with_apostrophe_does_not_swallow_later_comments() {
    let src = "var s = `don't`;\n// keep me\nvar t = 1;\n";
    assert_eq!(
        comment_texts(src),
        vec![(CommentForm::Line, "// keep me".to_string())]
    );
}

#[test]
fn test_trivia_slashes_inside_template_and_string_are_not_comments() {
    let src = "var a = `http://x`;\nvar b = \"//y\";\nvar c = '/';\n";
    assert!(comment_texts(src).is_empty());
}

#[test]
fn test_trivia_block_comment_spans_its_delimiters() {
    let src = "const /* skip */ x = 1;";
    assert_eq!(
        comment_texts(src),
        vec![(CommentForm::Block, "/* skip */".to_string())]
    );
}

#[test]
fn test_trivia_doc_comment_token_is_reported_as_doc() {
    let src = "/// docs\nfn f() {}\n// plain\n";
    assert_eq!(
        comment_texts(src),
        vec![
            (CommentForm::Doc, "/// docs".to_string()),
            (CommentForm::Line, "// plain".to_string()),
        ]
    );
}

#[test]
fn test_trivia_tokens_match_plain_tokenize() {
    let src = "fn f() { /* c */ return 1; } // t\n";
    let lexed = tokenize_with_trivia(src).expect("source lexes");
    let plain = tokenize(src).expect("source lexes");
    assert_eq!(lexed.tokens, plain);
}

#[test]
fn test_trivia_invalid_source_is_refused() {
    assert!(tokenize_with_trivia("var x = \u{1};").is_err());
}

/// `!isnew` is read again from its name: the comments met before must still be
/// there, each once.
#[test]
fn test_trivia_a_negated_name_keeps_the_comments_around_it() {
    let source = "/* a */ if (!isnew /* b */) {} // c";
    let texts: Vec<String> = comment_texts(source)
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    assert_eq!(texts, ["/* a */", "/* b */", "// c"]);
}
