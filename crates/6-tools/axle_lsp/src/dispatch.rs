//! Request machinery shared by every handler: the debounced, off-reactor
//! re-analysis pipeline and the panic-trapping document accessor. Kept
//! out of [`crate::server`] so the dispatcher stays pure trait routing.

use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::time::Duration;

use tower_lsp::lsp_types::Url;

use crate::analysis::analyze_project;
use crate::diagnostics;
use crate::document::Document;
use crate::server::AxleLanguageServer;

/// Settle window before a `didChange` triggers analysis. 150 ms is long
/// enough to coalesce a keystroke burst into one re-analysis, short
/// enough that diagnostics don't feel laggy.
const DEBOUNCE_MS: u64 = 150;

/// Whether a re-analysis waits out the keystroke settle window first.
/// `didChange` coalesces bursts; `didOpen` / `didSave` have no burst to
/// coalesce and must not delay the editor's first-paint requests.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Settle {
    Debounced,
    Immediate,
}

impl AxleLanguageServer {
    /// Re-run the full pipeline for `uri` (off the async reactor, with an
    /// optional debounce), replace the document's cached report, and push
    /// diagnostics. The analysis is dropped if a newer edit superseded
    /// the snapshot it ran against, so stale diagnostics never land.
    pub(crate) async fn reanalyze(&self, uri: Url, settle: Settle) {
        let generation = {
            let mut g = self.analysis_gen.entry(uri.clone()).or_insert(0);
            *g += 1;
            *g
        };
        if settle == Settle::Debounced {
            tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS)).await;
        }
        if self.analysis_gen.get(&uri).map(|g| *g) != Some(generation) {
            return; // a newer edit arrived during the settle window
        }

        // Snapshot (text, version) together so diagnostics are labelled
        // with the exact text they describe.
        let (text, version) = match self.documents.get(&uri) {
            Some(d) => (d.text(), d.version),
            None => return,
        };
        // `file://` URIs convert to a filesystem path; for any other
        // scheme (rare from an editor) fall back to the raw path component.
        let path = uri
            .to_file_path()
            .unwrap_or_else(|_| PathBuf::from(uri.path()));

        // The pipeline (project discovery + lex + parse + sema) is
        // CPU-bound and reads sibling files from disk; run it off the
        // reactor. The active buffer's unsaved `text` wins; siblings from disk.
        let report = match tokio::task::spawn_blocking(move || {
            let model = axle_project::discover(&path);
            analyze_project(&model, &path, &text)
        })
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(?uri, error = %e, "analysis task failed to join");
                return;
            }
        };
        // Publish only the active file's diagnostics; sibling-module errors
        // belong to those files.
        let diagnostics = diagnostics::collect_for_source(&report, report.source_id);
        // `report.analysis` carries the recovered HIR even with semantic
        // errors, so it is the primary source for hover/goto/completion.
        // `last_good_analysis` is the offset-accurate fallback for the
        // queries the current report can't serve: it is refreshed whenever
        // lex and parse both succeeded — its byte offsets then still
        // address the rope, even if sema found errors. A lex/parse error
        // shifts offsets, so the previous snapshot is kept rather than
        // overwritten with offset-shifted data. Cloning only on a
        // syntactically-valid analysis also avoids deep-cloning the HIR on
        // every keystroke.
        let offsets_valid = report.lex_errors.is_empty() && report.parse_errors.is_empty();
        let new_good = if offsets_valid {
            report.analysis.clone()
        } else {
            None
        };
        tracing::debug!(
            ?uri,
            has_analysis = report.analysis.is_some(),
            sema_errors = report.semantic_errors.len(),
            parse_errors = report.parse_errors.len(),
            "reanalyze complete"
        );

        // Guarded write: drop the result if the document advanced past the
        // analysed snapshot (a newer edit is in flight).
        {
            let Some(mut d) = self.documents.get_mut(&uri) else {
                return;
            };
            if d.version != version {
                return;
            }
            if let Some(good) = new_good {
                d.last_good_analysis = Some(good);
            }
            d.report = Some(report);
        }

        self.client
            .publish_diagnostics(uri, diagnostics, Some(version))
            .await;
    }

    /// Run `f` against the cached document, trapping panics. Returns the
    /// fallback value if the document is unknown or `f` panics.
    pub(crate) fn with_doc<R>(&self, uri: &Url, fallback: R, f: impl FnOnce(&Document) -> R) -> R {
        let Some(doc) = self.documents.get(uri) else {
            return fallback;
        };
        // `AssertUnwindSafe` is sound here: DashMap shards use
        // non-poisonable `RwLock`s, so the read guard held across `f`
        // drops cleanly on unwind without leaving the map inconsistent.
        match panic::catch_unwind(AssertUnwindSafe(|| f(&doc))) {
            Ok(v) => v,
            Err(panic) => {
                tracing::error!(?uri, ?panic, "handler panicked");
                fallback
            }
        }
    }
}
