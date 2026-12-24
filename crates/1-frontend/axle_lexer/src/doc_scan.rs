//! The documentation comments of a source, ready to read.
//!
//! The comments are the ones the lexer met ([`crate::trivia`]), so a `/**`
//! inside a string is never one of them, and a file with an error keeps the
//! documentation around it.
//!
//! Entry: any text. Exit: its documentation in source order, each piece with
//! where it is written and its lines, ready for a `@param` / `@return` parser.

use std::ops::Range;

use axle_diagnostics::SourceId;

use crate::lexer::lex;
use crate::trivia::CommentForm;

/// One piece of documentation: a `/** … */`, or a run of `///` lines.
#[derive(Debug, Clone)]
pub struct DocBlock {
    /// [`CommentForm::Block`] or [`CommentForm::Doc`].
    pub form: CommentForm,
    /// Byte offset of the opening `/`.
    pub start: usize,
    /// Byte offset just past the last byte of the comment. Used to test
    /// adjacency to a following declaration.
    pub end: usize,
    /// The text without its framing (`/**`, the `*` of each line, `///`), and
    /// without blank lines at either end. Never empty.
    pub lines: Vec<String>,
}

/// The documentation written in `source`, in source order. A piece that says
/// nothing is left out.
pub fn scan_doc_blocks(source: &str) -> Vec<DocBlock> {
    let (lexed, _errors) = lex(source, SourceId::ANONYMOUS);
    let mut blocks: Vec<DocBlock> = Vec::new();
    for comment in lexed.comments {
        let written = comment.span.start() as usize..comment.span.end() as usize;
        let text = &source[written.clone()];
        match comment.form {
            CommentForm::Line => {}
            CommentForm::Block => blocks.extend(DocBlock::of_a_block(text, written)),
            CommentForm::Doc => match blocks.last_mut() {
                Some(run) if run.goes_on_at(written.start, source) => {
                    run.lines.push(line_text(text));
                    run.end = written.end;
                }
                _ => blocks.push(DocBlock::of_a_line(text, written)),
            },
        }
    }
    for block in &mut blocks {
        trim_blank_ends(&mut block.lines);
    }
    blocks.retain(|block| !block.lines.is_empty());
    blocks
}

impl DocBlock {
    /// The `/** … */` written as `text`; `None` for a plain `/* … */` and for
    /// `/**/`, which is an empty comment.
    fn of_a_block(text: &str, written: Range<usize>) -> Option<Self> {
        let inner = text.strip_prefix("/**")?.strip_suffix("*/")?;
        Some(Self {
            form: CommentForm::Block,
            start: written.start,
            end: written.end,
            lines: inner.lines().map(block_line_text).collect(),
        })
    }

    /// A run that starts with the `///` line written as `text`.
    fn of_a_line(text: &str, written: Range<usize>) -> Self {
        Self {
            form: CommentForm::Doc,
            start: written.start,
            end: written.end,
            lines: vec![line_text(text)],
        }
    }

    /// Whether a `///` at byte `start` is the next line of this run.
    fn goes_on_at(&self, start: usize, source: &str) -> bool {
        let between = &source[self.end..start];
        self.form == CommentForm::Doc
            && between.trim().is_empty()
            && between.matches('\n').count() == 1
    }
}

/// What a `///` line says. Only the space after the slashes is framing: any
/// other indentation belongs to the text.
fn line_text(line: &str) -> String {
    let text = line.strip_prefix("///").unwrap_or(line);
    text.strip_prefix(' ')
        .unwrap_or(text)
        .trim_end()
        .to_string()
}

/// What a line of a `/** … */` says, without the ` * ` it may start with. The
/// indentation after it is kept, so a diagram survives.
fn block_line_text(line: &str) -> String {
    let line = line.trim_start();
    let text = match line.strip_prefix('*') {
        Some(framed) => framed.strip_prefix(' ').unwrap_or(framed),
        None => line,
    };
    text.trim_end().to_string()
}

fn trim_blank_ends(lines: &mut Vec<String>) {
    let blank_at_the_end = lines
        .iter()
        .rev()
        .take_while(|line| line.is_empty())
        .count();
    lines.truncate(lines.len() - blank_at_the_end);
    let blank_at_the_start = lines.iter().take_while(|line| line.is_empty()).count();
    lines.drain(..blank_at_the_start);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scan_doc_blocks_recovers_block_and_strips_framing() {
        let src = "/**\n * First line.\n * @param a the arg\n */\nfn f() {}";
        let blocks = scan_doc_blocks(src);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].lines,
            vec!["First line.".to_string(), "@param a the arg".to_string()]
        );
        // `end` lands just past the `*/`.
        assert_eq!(&src[blocks[0].end..blocks[0].end + 3], "\nfn");
    }

    #[test]
    fn test_scan_doc_blocks_ignores_plain_block_and_string() {
        let src = "/* not doc */\nfn g() : string { return \"/** in string */\"; }";
        assert!(scan_doc_blocks(src).is_empty());
    }

    #[test]
    fn test_scan_doc_blocks_template_with_quote_does_not_derail_recovery() {
        let src = "const T = `it's /** not doc */`;\n/** Real. */\nfn f() {}";
        let blocks = scan_doc_blocks(src);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].lines, vec!["Real.".to_string()]);
    }

    #[test]
    fn test_scan_doc_blocks_line_template_with_quote_does_not_derail_recovery() {
        let src = "const T = `it's`;\n/// Real.\nfn f() {}";
        let blocks = scan_doc_blocks(src);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].lines, vec!["Real.".to_string()]);
    }

    #[test]
    fn test_scan_doc_blocks_skips_empty_block() {
        assert!(scan_doc_blocks("/***/\n/**  */").is_empty());
    }

    #[test]
    fn test_scan_doc_blocks_line_collapses_consecutive_run() {
        let src = "/// First line.\n/// @param a the arg\nfn f() {}";
        let blocks = scan_doc_blocks(src);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].lines,
            vec!["First line.".to_string(), "@param a the arg".to_string()]
        );
        // `end` lands just past the last doc line's text.
        assert_eq!(&src[blocks[0].end..blocks[0].end + 3], "\nfn");
    }

    #[test]
    fn test_scan_doc_blocks_line_ignores_plain_and_string_slashes() {
        // A normal `//` comment and a `///` inside a string must not be
        // recovered as doc blocks.
        let src = "// not a doc\nfn g() : string { return \"http:///x\"; }";
        assert!(scan_doc_blocks(src).is_empty());
    }

    #[test]
    fn test_scan_doc_blocks_line_separate_runs_split_on_code() {
        let src = "/// header\nlet x = 1;\n/// body\nfn f() {}";
        let blocks = scan_doc_blocks(src);
        assert_eq!(blocks.len(), 2, "a statement between runs splits them");
    }

    fn scanned(source: &str) -> Vec<(CommentForm, Vec<String>)> {
        scan_doc_blocks(source)
            .into_iter()
            .map(|block| (block.form, block.lines))
            .collect()
    }

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|line| (*line).to_string()).collect()
    }

    #[test]
    fn test_scan_doc_blocks_mixes_both_forms_in_source_order() {
        let source = "/** One. */\n/// Two.\n/** Three. */\n/// Four.";
        assert_eq!(
            scanned(source),
            [
                (CommentForm::Block, lines(&["One."])),
                (CommentForm::Doc, lines(&["Two."])),
                (CommentForm::Block, lines(&["Three."])),
                (CommentForm::Doc, lines(&["Four."])),
            ]
        );
    }

    #[test]
    fn test_scan_doc_blocks_a_run_stops_at_a_blank_line_or_a_comment() {
        for between in ["\n\n", "\r\n\r\n", "\n// note\n", "\n/* note */\n"] {
            let source = format!("/// One.{between}/// Two.");
            let expected = [
                (CommentForm::Doc, lines(&["One."])),
                (CommentForm::Doc, lines(&["Two."])),
            ];
            assert_eq!(scanned(&source), expected, "{between:?}");
        }
    }

    #[test]
    fn test_scan_doc_blocks_keeps_the_layout_of_the_text() {
        let block = "/**\r\n *\r\n * a\r\n *\r\n *   b\r\n */";
        let run = "    ///\r\n    /// a\r\n    ///\r\n    ///   b";
        assert_eq!(scanned(block)[0].1, lines(&["a", "", "  b"]));
        assert_eq!(scanned(run)[0].1, lines(&["a", "", "  b"]));
    }

    #[test]
    fn test_scan_doc_blocks_survives_an_error_around_it() {
        let source = "let a = #;\n/** One. */\nlet b = \"open;\n/// Two.\n'";
        assert_eq!(scanned(source).len(), 2);
    }

    #[test]
    fn test_scan_doc_blocks_an_unclosed_opener_documents_nothing() {
        for source in ["/** never closed", "/* open /** a */", "` /** a */"] {
            assert!(scan_doc_blocks(source).is_empty(), "{source}");
        }
    }
}
