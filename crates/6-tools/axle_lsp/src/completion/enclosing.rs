//! The user function around a byte offset.
//!
//! One door for every query that asks "which function is the cursor in":
//! bare-identifier completion and receiver resolution. The extents themselves
//! are `axle_hir`'s ([`HirFunction::extent`], [`HirProgram::user_function_at`]);
//! this module owns only how far a snapshot's extents can be believed.
//!
//! Entry: a built program, the document's source id and a byte offset.
//! Exit: a function declared in that source, never a synthesised one.

use ropey::Rope;

use axle_diagnostics::SourceId;
use axle_hir_core::naming;

use axle_hir::program::{HirFunction, HirProgram};

use crate::session::{
    analysis::AnalysisReport,
    document::{AnalysisOrigin, Document},
};

/// How far an analysis' function extents can be believed at the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExtentTrust {
    /// The source parsed cleanly and addresses the live rope: a function's
    /// extent is its real extent, so a cursor outside every function is
    /// between functions.
    Exact,
    /// The snapshot predates the edit, or the parser recovered from an error
    /// and may have cut a body short: a cursor just past a body end can still
    /// be inside that function in the live buffer.
    Recovered,
}

impl ExtentTrust {
    /// The trust owed to the analysis of `origin` for `doc`.
    pub(crate) fn of(doc: &Document, origin: AnalysisOrigin) -> Self {
        match origin {
            AnalysisOrigin::LastGood => Self::Recovered,
            AnalysisOrigin::Current => match doc.report.as_ref() {
                Some(report)
                    if report.lex_errors.is_empty()
                        && report.parse_errors.is_empty()
                        && Self::addresses_rope(doc, report) =>
                {
                    Self::Exact
                }
                Some(_) | None => Self::Recovered,
            },
        }
    }
}

impl ExtentTrust {
    /// Whether the report analysed the text the rope holds now: a report that
    /// outlived an edit has extents that stop short of the live buffer. The
    /// content is compared, not only the length, because an edit can replace
    /// text with text of the same size.
    fn addresses_rope(doc: &Document, report: &AnalysisReport) -> bool {
        report
            .source_map
            .file(report.source_id)
            .is_some_and(|file| {
                let text: &str = &file.text;
                text.len() == doc.rope.len_bytes() && rope_spells(&doc.rope, text)
            })
    }
}

/// Whether `rope` holds exactly `text`, compared chunk by chunk so no copy of
/// either side is made.
fn rope_spells(rope: &Rope, text: &str) -> bool {
    let mut rest = text;
    for chunk in rope.chunks() {
        match rest.strip_prefix(chunk) {
            Some(tail) => rest = tail,
            None => return false,
        }
    }
    rest.is_empty()
}

impl ExtentTrust {
    /// The user function enclosing `offset` and — only when the extents are
    /// [`ExtentTrust::Recovered`] — else the one that starts closest before it.
    /// Without that fallback every in-scope local would vanish the moment a
    /// mid-edit cursor moves to a new line past a truncated body; with it on an
    /// exact analysis, the locals of the function above would leak into the gap
    /// between two functions.
    pub(crate) fn function_at(
        self,
        hir: &HirProgram,
        source: SourceId,
        offset: u32,
    ) -> Option<&HirFunction> {
        let enclosing = hir.user_function_at(source, offset);
        match self {
            Self::Exact => enclosing,
            Self::Recovered => enclosing.or_else(|| Self::nearest_preceding(hir, source, offset)),
        }
    }

    /// The user function of `source` whose extent starts last at or before
    /// `offset`.
    fn nearest_preceding(hir: &HirProgram, source: SourceId, offset: u32) -> Option<&HirFunction> {
        hir.functions
            .iter()
            .filter(|function| !naming::is_synthetic_function(&function.name))
            .filter_map(|function| Some((function, function.extent(source)?)))
            .filter(|(_, extent)| extent.start <= offset)
            .max_by_key(|(_, extent)| extent.start)
            .map(|(function, _)| function)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::analysis::analyze_once;

    const ANALYSED: &str = "fn main() : i32 { return 0; }\n";
    /// Long enough that the rope splits the text over several chunks.
    const MULTI_CHUNK_BYTES: usize = 10_000;

    fn analysed_document() -> Document {
        let mut doc = Document::new(ANALYSED, 1);
        doc.report = Some(analyze_once(ANALYSED, "/tmp/scratch.axle"));
        doc
    }

    #[test]
    fn test_extent_trust_unedited_document_is_exact() {
        let doc = analysed_document();
        assert_eq!(
            ExtentTrust::of(&doc, AnalysisOrigin::Current),
            ExtentTrust::Exact
        );
    }

    #[test]
    fn test_extent_trust_same_length_edit_is_recovered() {
        let mut doc = analysed_document();
        doc.rope = Rope::from_str(&ANALYSED.replace("return 0;", "return 1;"));
        assert_eq!(doc.rope.len_bytes(), ANALYSED.len());
        assert_eq!(
            ExtentTrust::of(&doc, AnalysisOrigin::Current),
            ExtentTrust::Recovered
        );
    }

    #[test]
    fn test_rope_spells_compares_across_chunk_boundaries() {
        let text = "x".repeat(MULTI_CHUNK_BYTES);
        let rope = Rope::from_str(&text);
        assert!(rope_spells(&rope, &text));
        assert!(!rope_spells(&rope, &text[1..]));
        assert!(!rope_spells(&rope, &format!("{text}y")));
    }
}
