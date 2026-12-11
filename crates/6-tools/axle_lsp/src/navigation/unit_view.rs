//! The program and the source map one navigation request reads together.
//!
//! Every navigation question asks the HIR for a fact and the source map for the
//! text or the editor position it sits at, so the pair travels as one value: the
//! helpers that need both are methods of it instead of free functions repeating
//! the same two arguments. Both halves come from one [`AnalysisReport`], which is
//! what keeps a span's `SourceId` valid in the map beside it.
//!
//! Entry: a report with an analysis. Exit: a read-only view; nothing is written.

use tower_lsp::lsp_types::{Location, Url};

use axle_diagnostics::{SourceMap, Span};

use axle_hir::program::HirProgram;

use crate::session::analysis::AnalysisReport;
use crate::session::conversions::{to_tower_range, uri_for_source};
use crate::session::document::Document;

/// The project-unit HIR and the source map its spans address.
#[derive(Debug, Clone, Copy)]
pub(crate) struct UnitView<'a> {
    pub(crate) hir: &'a HirProgram,
    pub(crate) source_map: &'a SourceMap,
}

impl<'a> UnitView<'a> {
    /// The view over `report`'s analysis, `None` when the report carries none.
    pub(crate) fn of_report(report: &'a AnalysisReport) -> Option<Self> {
        let analysis = report.analysis.as_ref()?;
        Some(Self {
            hir: &analysis.hir,
            source_map: &report.source_map,
        })
    }

    /// The view over `doc`'s current report, `None` while no analysis landed.
    pub(crate) fn of_document(doc: &'a Document) -> Option<Self> {
        Self::of_report(doc.report.as_ref()?)
    }

    /// The editor location of `span`. The span may sit in another project file,
    /// so its URI is resolved from its own source; `fallback` (cloned because the
    /// request owns it) stands in for a buffer whose path is not a file path.
    pub(crate) fn location_of(&self, span: Span, fallback: &Url) -> Option<Location> {
        let uri =
            uri_for_source(self.source_map, span.source()).unwrap_or_else(|| fallback.clone());
        let range = to_tower_range(self.source_map.span_to_lsp_range(span)?);
        Some(Location { uri, range })
    }
}
