//! The source-ordered, drainable list of a source's comments.
//!
//! Entry: the lexer's comment spans. Exit: each comment handed out at most
//! once, in source order, either as leading trivia of a node
//! ([`Trivia::take_before`]) or as the comment trailing a node on its line
//! ([`Trivia::take_trailing`]).

use axle_lexer::{innermost_open_before, tokenize_with_trivia, BracketFamily, CommentSpan};

use super::comment::Comment;
use super::directives::FmtOffRegion;

/// The byte range an item occupies in the source.
#[derive(Clone, Copy, Debug)]
pub struct ItemExtent {
    /// Offset of the item's first byte.
    pub start: u32,
    /// Offset one past the item's last byte.
    pub end: u32,
}

/// A source-ordered, drainable list of the source's comments.
#[derive(Debug, Default)]
pub struct Trivia {
    comments: Vec<Comment>,
    next: usize,
    fmt_off: Vec<FmtOffRegion>,
}

impl Trivia {
    /// The cursor over the comments `spans` locate in `source`, plus the
    /// directive regions they open.
    pub fn from_spans(source: &str, spans: &[CommentSpan]) -> Self {
        let comments: Vec<Comment> = spans.iter().map(|s| Comment::read(source, s)).collect();
        let fmt_off = FmtOffRegion::lift(source, &comments);
        Trivia {
            comments,
            next: 0,
            fmt_off,
        }
    }

    /// The cursor over `source`, lexing it for its comments. A source that
    /// does not lex has no comments to recover: the caller refuses it at the
    /// same point.
    #[cfg(test)]
    pub fn scan(source: &str) -> Self {
        match axle_lexer::tokenize_with_trivia(source) {
            Ok(lexed) => Trivia::from_spans(source, &lexed.comments),
            Err(_) => Trivia::default(),
        }
    }

    /// Forget the regions that open inside one of `extents`: a directive written
    /// in an item's body is an ordinary comment, and a `// fmt: off` there with no
    /// `// fmt: on` would otherwise fence every item after it.
    pub fn discard_regions_inside(&mut self, extents: &[ItemExtent]) {
        self.fmt_off.retain(|r| {
            !extents
                .iter()
                .any(|extent| r.start > extent.start && r.start < extent.end)
        });
    }

    /// Whether the construct beginning at `start` opens inside a region the
    /// formatter must leave untouched.
    ///
    /// The question is where the construct *starts*, not whether its extent
    /// overlaps the region: a directive written inside a function body is an
    /// ordinary comment (the item-level contract), and the function's span
    /// covers it without the function being the thing the author fenced.
    pub fn is_fmt_off(&self, start: u32) -> bool {
        self.fmt_off
            .iter()
            .any(|r| start >= r.start && start < r.end)
    }

    /// Drain and return every not-yet-emitted comment that begins before
    /// byte offset `pos`.
    pub fn take_before(&mut self, pos: u32) -> Vec<Comment> {
        let mut out = Vec::new();
        while let Some(c) = self.comments.get(self.next) {
            if c.start >= pos {
                break;
            }
            out.push(c.clone());
            self.next += 1;
        }
        out
    }

    /// Take the next comment when it trails the node that starts before
    /// `after`: it follows the node's last token on that token's line, and no
    /// later sibling starts before it.
    ///
    /// `after` is only a lower bound — a compound node's recorded span ends at
    /// its first token, so its closing brace can sit several lines further on.
    /// A comment on the same line as `after` trails; one on a later line trails
    /// only when what precedes it on its line closes a statement (`;` or `}`),
    /// which keeps `} // note` with the block it closes whether the author wrote
    /// the block on one line or the formatter spread it over several.
    ///
    /// `next_start` is the first byte of the sibling that follows the node (the
    /// end of the run for the last one). A comment past that point sits behind
    /// the sibling's tokens (`a(); b(); // note` trails `b`, not `a`) and is
    /// the sibling's to claim. Returns `None` for a leading/standalone comment
    /// on a line of its own or when none remains.
    pub fn take_trailing(&mut self, src: &str, after: u32, next_start: u32) -> Option<Comment> {
        let c = self.comments.get(self.next)?;
        if c.start < after || c.start >= next_start {
            return None;
        }
        let gap = src.get(after as usize..c.start as usize)?;
        if !follows_a_node_end(gap) {
            return None;
        }
        let taken = c.clone();
        self.next += 1;
        Some(taken)
    }

    /// Whether any comment remains undrained.
    #[cfg(test)]
    pub fn has_remaining(&self) -> bool {
        self.next < self.comments.len()
    }

    /// Whether the next undrained comment begins before byte offset `pos`,
    /// without consuming it. Lets a caller that would re-emit a span itself
    /// (a compacted single-line block) detect interior comments it cannot
    /// preserve and defer to the multi-line form that drains them properly.
    pub fn has_comment_before(&self, pos: u32) -> bool {
        self.comments.get(self.next).is_some_and(|c| c.start < pos)
    }

    /// Whether any comment still undrained begins in `start..end`, without
    /// consuming it. A range question rather than a next-one question:
    /// reordering a run of siblings would change which node each comment
    /// drains onto, so a caller sorts only when the whole range is clear.
    pub fn has_comment_between(&self, start: u32, end: u32) -> bool {
        self.comments
            .get(self.next..)
            .unwrap_or_default()
            .iter()
            .any(|c| c.start >= start && c.start < end)
    }
}

/// Whether a comment preceded by `gap` — the source from the node's recorded
/// end up to the comment — sits right after the node's last token.
///
/// A gap that leaves a delimiter open puts the comment inside the node (in its
/// header, or on the line that opens its body): the node's own lowering drains
/// it, and claiming it here would carry it past the node's closing brace.
fn follows_a_node_end(gap: &str) -> bool {
    if leaves_delimiter_open(gap) {
        return false;
    }
    match gap.rsplit_once('\n') {
        None => true,
        Some((_, line_head)) => line_head.trim_end().ends_with([';', '}']),
    }
}

/// Whether `text` opens a `(`, `[` or `{` it does not close.
///
/// Read off the lexer's tokens, so a delimiter inside a string, a character
/// literal, a template or a comment is never seen. A text that does not lex is
/// answered "open": the conservative direction, because an open delimiter
/// leaves the comment to the node's own lowering instead of claiming it as a
/// trailing comment it may not be.
fn leaves_delimiter_open(text: &str) -> bool {
    let Ok(lexed) = tokenize_with_trivia(text) else {
        return true;
    };
    [
        BracketFamily::Paren,
        BracketFamily::Square,
        BracketFamily::Curly,
    ]
    .into_iter()
    .any(|family| innermost_open_before(&lexed.tokens, lexed.tokens.len(), family).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scan_recovers_line_comment() {
        let mut t = Trivia::scan("// hello\nfn f() {}");
        let taken = t.take_before(9);
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].lines, vec!["// hello".to_string()]);
        assert!(!taken[0].block);
    }

    #[test]
    fn test_scan_ignores_slashes_inside_string() {
        let t = Trivia::scan("fn f() { let x = \"http://x\"; }");
        assert!(!t.has_remaining());
    }

    #[test]
    fn test_scan_ignores_slashes_inside_template() {
        let t = Trivia::scan("fn f() { var u = `http://x`; }");
        assert!(!t.has_remaining());
    }

    #[test]
    fn test_scan_keeps_comments_after_a_template_holding_an_apostrophe() {
        let mut t = Trivia::scan("var s = `don't`;\n// keep me\nvar t = 1;\n");
        let taken = t.take_before(u32::MAX);
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].lines, vec!["// keep me".to_string()]);
    }

    #[test]
    fn test_take_before_drains_in_order_once() {
        let mut t = Trivia::scan("// a\n// b\ncode");
        assert_eq!(t.take_before(5).len(), 1);
        assert_eq!(t.take_before(100).len(), 1);
        assert!(!t.has_remaining());
    }

    #[test]
    fn test_block_comment_frames_continuation_lines() {
        let mut t = Trivia::scan("/**\n * doc\n */\ncode");
        let taken = t.take_before(20);
        assert_eq!(taken.len(), 1);
        assert!(taken[0].block);
        assert_eq!(taken[0].lines[0], "/**");
        assert_eq!(taken[0].lines[1], " * doc");
    }

    #[test]
    fn test_take_trailing_claims_a_comment_on_the_nodes_own_line() {
        let src = "a(); // note\nb();\n";
        let mut t = Trivia::scan(src);
        let next_start = src.find("b()").expect("sibling") as u32;
        assert!(t.take_trailing(src, 4, next_start).is_some());
    }

    #[test]
    fn test_take_trailing_refuses_a_comment_behind_the_next_sibling() {
        let src = "a(); b(); // note\n";
        let mut t = Trivia::scan(src);
        let next_start = src.find("b()").expect("sibling") as u32;
        assert!(t.take_trailing(src, 4, next_start).is_none());
        assert!(t.has_remaining(), "the comment stays for the sibling");
        assert!(t.take_trailing(src, 9, u32::MAX).is_some());
    }

    #[test]
    fn test_take_trailing_claims_a_comment_after_the_closing_brace_of_a_spread_node() {
        let src = "while (c) {\n    a();\n} // note\nb();\n";
        let mut t = Trivia::scan(src);
        let next_start = src.find("b()").expect("sibling") as u32;
        assert!(t.take_trailing(src, 5, next_start).is_some());
    }

    #[test]
    fn test_take_trailing_refuses_a_comment_inside_the_nodes_header() {
        let src = "if (x == // note\n    1) {}\nb();\n";
        let mut t = Trivia::scan(src);
        let next_start = src.find("b()").expect("sibling") as u32;
        assert!(t.take_trailing(src, 2, next_start).is_none());
        assert!(t.has_remaining(), "the comment stays for the node's body");
    }

    #[test]
    fn test_take_trailing_refuses_a_comment_on_the_line_opening_the_body() {
        let src = "while (c) { // loop\n}\nb();\n";
        let mut t = Trivia::scan(src);
        let next_start = src.find("b()").expect("sibling") as u32;
        assert!(t.take_trailing(src, 5, next_start).is_none());
    }

    #[test]
    fn test_take_trailing_ignores_delimiters_inside_literals_and_comments() {
        let src = "f(\")\"); // note\nb();\n";
        let mut t = Trivia::scan(src);
        let next_start = src.find("b()").expect("sibling") as u32;
        assert!(t.take_trailing(src, 1, next_start).is_some());
    }

    #[test]
    fn test_leaves_delimiter_open_skips_char_literals_and_templates() {
        assert!(!leaves_delimiter_open("f('('); "));
        assert!(!leaves_delimiter_open("f(`(`); "));
        assert!(leaves_delimiter_open("f('('; "));
    }

    #[test]
    fn test_leaves_delimiter_open_answers_open_for_text_that_does_not_lex() {
        assert!(leaves_delimiter_open("\"never closed"));
    }

    #[test]
    fn test_take_trailing_refuses_a_comment_on_a_line_of_its_own() {
        let src = "while (c) {\n    a();\n}\n// note\nb();\n";
        let mut t = Trivia::scan(src);
        let next_start = src.find("b()").expect("sibling") as u32;
        assert!(t.take_trailing(src, 5, next_start).is_none());
    }
}
