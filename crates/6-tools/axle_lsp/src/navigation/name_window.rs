//! The tokens of a source window: the one text-recovery primitive the navigation
//! handlers share while declaration names carry no span of their own.
//!
//! A file is lexed once per analysis and a window is a cut in that list, so asking
//! once per declaration costs the window and never the file. A token the window
//! cuts in two is left out; the code inside a string's `${…}` is part of the list.
//!
//! Entry: a [`UnitView`], a source id and a byte range. Exit: the window's tokens,
//! with spans addressing the whole file.

use axle_diagnostics::SourceId;
use axle_lexer::SpannedToken;

use super::unit_view::UnitView;

impl<'a> UnitView<'a> {
    /// Every token of `source`; none for a file the source map does not hold.
    pub(crate) fn tokens_of(&self, source: SourceId) -> &'a [SpannedToken] {
        self.lexed.tokens_of(self.source_map, source)
    }

    /// The tokens written entirely inside `[start, end)` of `source`.
    pub(crate) fn tokens_in(
        &self,
        source: SourceId,
        start: usize,
        end: usize,
    ) -> Vec<&'a SpannedToken> {
        let tokens = self.tokens_of(source);
        let first = tokens.partition_point(|t| (t.span.start() as usize) < start);
        tokens
            .iter()
            .skip(first)
            .take_while(|t| (t.span.start() as usize) < end)
            .filter(|t| t.span.end() as usize <= end)
            .collect()
    }

    /// The tokens of `source` that start before byte `end`.
    pub(crate) fn tokens_before(&self, source: SourceId, end: u32) -> &'a [SpannedToken] {
        let tokens = self.tokens_of(source);
        let count = tokens.partition_point(|t| t.span.start() < end);
        tokens.get(..count).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::analysis::analyze_once;

    /// The texts of the tokens of `source` inside the bytes `start..end`.
    fn texts(source: &str, start: usize, end: usize) -> Vec<String> {
        let report = analyze_once(source, "window.axle");
        let unit = UnitView::of_report(&report).expect("an analysis");
        unit.tokens_in(report.source_id, start, end)
            .into_iter()
            .map(|t| source[t.span.start() as usize..t.span.end() as usize].to_string())
            .collect()
    }

    #[test]
    fn test_tokens_in_leaves_out_the_tokens_the_window_cuts() {
        let source = "fn alpha() : void { }";
        assert_eq!(texts(source, 1, 8), ["alpha"]);
        assert_eq!(texts(source, 3, 10), ["alpha", "(", ")"]);
        assert!(texts(source, 4, 8).is_empty());
    }

    #[test]
    fn test_tokens_in_a_window_past_the_end_is_empty() {
        assert!(texts("fn a() : void { }", 400, 900).is_empty());
    }

    #[test]
    fn test_tokens_in_reads_the_code_of_a_hole() {
        let source = "fn a(n : i32) : string { return \"é ${n}\"; }";
        let hole = source.find("n}").expect("the hole");
        assert_eq!(texts(source, hole, hole + 1), ["n"]);
    }
}
