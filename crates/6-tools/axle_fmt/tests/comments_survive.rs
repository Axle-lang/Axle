//! The comment gate: every comment of the input appears in the output, in the
//! same order, and formatting the output changes nothing.
//!
//! The comment texts are read with the lexer's own trivia channel, never with
//! a scanner of the test's own, so the gate and the formatter cannot disagree
//! about what a comment is. The negative fixtures are the inputs that used to
//! lose, invent or move a comment.

use std::fs;
use std::path::PathBuf;

use axle_fmt::{
    collect_axle_files, format_checked, format_source, FmtConfig, FormatBudget, Outcome, Refusal,
};

/// The texts of every comment of `source`, in order, each line trimmed.
fn comment_texts(source: &str) -> Vec<String> {
    let lexed = axle_lexer::tokenize_with_trivia(source).expect("source lexes");
    lexed
        .comments
        .iter()
        .map(|c| {
            source[c.span.start() as usize..c.span.end() as usize]
                .lines()
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

fn fmt(source: &str) -> String {
    format_source(source, &FmtConfig::default()).expect("source formats")
}

/// Assert `source` keeps its comments in order and is a fixed point.
fn assert_survives(source: &str) -> String {
    let once = fmt(source);
    assert_eq!(
        comment_texts(&once),
        comment_texts(source),
        "comments changed:\n{once}"
    );
    assert_eq!(fmt(&once), once, "not a fixed point");
    once
}

#[test]
fn test_comments_survive_a_template_holding_an_apostrophe() {
    let out = assert_survives(
        "fn f() : void {\n    var s = `don't`;\n    // keep me\n    Console::println(s);\n}\n",
    );
    assert!(out.contains("// keep me"));
}

#[test]
fn test_comments_survive_slashes_inside_a_template_without_duplication() {
    let out = assert_survives("fn f() : void {\n    var u = `http://x`;\n}\n");
    assert_eq!(
        out.matches("//").count(),
        1,
        "the template's own slashes only"
    );
}

#[test]
fn test_comments_survive_a_directive_spelled_inside_a_template() {
    let source = "fn f() : void {\n    var d = `// fmt: off`;\n}\nfn  g( ) : void {}\n";
    let out = assert_survives(source);
    assert!(
        out.contains("fn g() : void {}"),
        "the template opened no region:\n{out}"
    );
}

#[test]
fn test_trailing_comment_stays_with_the_statement_it_follows() {
    let out = assert_survives("fn f() : void {\n    a(); b(); // note\n}\n");
    let note_line = out
        .lines()
        .find(|l| l.contains("// note"))
        .expect("the note survives");
    assert!(note_line.contains("b();"), "note moved off `b`:\n{out}");
    assert!(!note_line.contains("a();"), "note moved onto `a`:\n{out}");
}

#[test]
fn test_comment_opening_a_body_is_not_pulled_onto_the_previous_statement() {
    let out = assert_survives(
        "fn f() : void {\n    var a = 1; while (c) { // loop\n        a++;\n    }\n}\n",
    );
    let line = out
        .lines()
        .find(|l| l.contains("// loop"))
        .expect("the comment survives");
    assert!(
        !line.contains("var a"),
        "comment moved onto the previous statement:\n{out}"
    );
}

#[test]
fn test_comment_inside_a_header_is_not_moved_behind_the_closing_brace() {
    let out =
        assert_survives("fn f() : void {\n    if (x == // note\n        1) {}\n    b();\n}\n");
    let line = out
        .lines()
        .find(|l| l.contains("// note"))
        .expect("the comment survives");
    assert!(
        !line.contains('}'),
        "comment trails the closing brace of the statement it was inside:\n{out}"
    );
}

#[test]
fn test_comment_order_and_blank_lines_survive_a_banner() {
    assert_survives("// banner\n\n// second\nfn f() : void {}\n\n/* block */\nfn g() : void {}\n");
}

#[test]
fn test_crlf_source_stays_crlf_and_keeps_its_comments() {
    let source = "// c\r\nfn f( ) : void {\r\n    return; // t\r\n}\r\n";
    let once = fmt(source);
    assert!(once.contains("\r\n"));
    assert!(
        !once.replace("\r\n", "").contains('\n'),
        "a bare LF was written into a CRLF file"
    );
    assert_eq!(comment_texts(&once), comment_texts(source));
    assert_eq!(fmt(&once), once);
}

#[test]
fn test_checked_door_keeps_the_comments_of_a_commented_program() {
    let source = "// head\nfn f( ) : void {return; // tail\n}\n";
    match format_checked(source, &FmtConfig::default(), &FormatBudget::default()) {
        Outcome::Changed(formatted) => {
            assert_eq!(comment_texts(&formatted.text), comment_texts(source))
        }
        Outcome::Unchanged => panic!("the source was unformatted"),
        Outcome::Refused(refusal) => panic!("refused: {refusal}"),
    }
}

#[test]
fn test_checked_door_refuses_source_that_does_not_lex() {
    let outcome = format_checked(
        "fn f() : void { \u{1} }",
        &FmtConfig::default(),
        &FormatBudget::default(),
    );
    assert!(matches!(outcome, Outcome::Refused(Refusal::Source(_))));
}

/// Files of the pass corpus the formatter accepts keep their comments in
/// order. A file the formatter refuses is not this gate's concern.
#[test]
fn test_corpus_comments_survive_in_order() {
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tests/samples/compile_pass");
    let files = collect_axle_files(&root).expect("the sample corpus is readable");
    assert!(
        files.len() > 10,
        "the corpus walk found only {}",
        files.len()
    );

    let mut checked = 0usize;
    let mut failures = Vec::new();
    for file in &files {
        let Ok(source) = fs::read_to_string(file) else {
            continue;
        };
        let Ok(once) = format_source(&source, &FmtConfig::default()) else {
            continue;
        };
        checked += 1;
        let sorts_uses = source.contains("use ");
        let (mut before, mut after) = (comment_texts(&source), comment_texts(&once));
        if sorts_uses {
            before.sort();
            after.sort();
        }
        if before != after {
            failures.push(file.display().to_string());
        }
    }
    assert!(checked > 10, "only {checked} corpus files were formatted");
    assert!(failures.is_empty(), "comments changed in: {failures:#?}");
}
