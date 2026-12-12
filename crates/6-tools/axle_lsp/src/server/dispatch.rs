//! Request machinery shared by every handler: the debounced, off-reactor
//! re-analysis pipeline and the panic-trapping document accessor. Kept
//! out of [`super::AxleLanguageServer`] so the dispatcher stays pure trait routing.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};
use std::time::Duration;

use tower_lsp::lsp_types::Url;

use super::AxleLanguageServer;
use crate::diagnostics;
use crate::session::analysis::{analyze_once, analyze_project};
use crate::session::document::Document;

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
        // `file://` URIs convert to a filesystem path. Any other scheme (an
        // untitled buffer) has no place on disk: it is analysed alone, because a
        // relative path made from the URI would be resolved against the
        // server's working directory and pull in an unrelated project.
        let path = uri.to_file_path().ok();
        let buffer_name = uri.path().to_string();

        // The pipeline (project discovery + lex + parse + sema) is
        // CPU-bound and reads sibling files from disk; run it off the
        // reactor. The active buffer's unsaved `text` wins; siblings from disk.
        let outcome = tokio::task::spawn_blocking(move || {
            trapped(|| match path {
                Some(path) => {
                    let model = axle_project::model::discover(&path);
                    analyze_project(&model, &path, &text)
                }
                None => analyze_once(&text, &buffer_name),
            })
        })
        .await;
        let report = match outcome {
            Ok(Ok(report)) => report,
            Ok(Err(reason)) => {
                // Squiggles from the last good run describe text that has
                // since changed; showing none is the honest answer to an
                // analysis that did not finish.
                tracing::error!(?uri, %reason, "analysis panicked");
                self.client
                    .publish_diagnostics(uri, Vec::new(), Some(version))
                    .await;
                return;
            }
            Err(e) => {
                tracing::error!(?uri, error = %e, "analysis task failed to join");
                return;
            }
        };
        // Publish only the active file's diagnostics; sibling-module errors
        // belong to those files.
        let diagnostics = diagnostics::collect_for_source(&report, report.source_id);
        // `report.analysis` carries the recovered HIR even with sema errors, so
        // it is what offset-derived handlers read. The last-good slot backs the
        // name policy alone, refreshed only when lex and parse both succeed (so
        // a later offset-shifted edit cannot stale the names, and no clone per
        // keystroke on a syntactically-invalid analysis).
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
                tracing::error!(?uri, panic = %panic_message(&*panic), "handler panicked");
                fallback
            }
        }
    }
}

/// Run `f`, turning a panic into the text it carried.
///
/// The one door through which a notification handler or a blocking analysis
/// runs code that reads a buffer it did not validate: a crash there would end
/// the handler's task, and the editor would keep what it last showed.
pub(crate) fn trapped<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    panic::catch_unwind(AssertUnwindSafe(f)).map_err(|payload| panic_message(&*payload))
}

/// The text a panic carried, for the log. A `Box<dyn Any>` payload debug-prints
/// as `Any { .. }`, which hides the one thing a crash report needs.
pub(crate) fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-text panic payload".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_panic_message_reads_str_and_string_payloads() {
        let literal = panic::catch_unwind(|| panic!("static reason")).expect_err("panics");
        assert_eq!(panic_message(&*literal), "static reason");
        let formatted =
            panic::catch_unwind(|| panic!("{}", String::from("owned reason"))).expect_err("panics");
        assert_eq!(panic_message(&*formatted), "owned reason");
    }

    #[test]
    fn test_trapped_returns_the_panic_text_and_passes_a_value_through() {
        assert_eq!(trapped(|| 3), Ok(3));
        assert_eq!(
            trapped(|| -> u32 { panic!("buffer shape") }),
            Err("buffer shape".to_string())
        );
    }

    #[test]
    fn test_panic_message_non_text_payload_has_a_placeholder() {
        let opaque: Box<dyn Any + Send> = Box::new(7_u32);
        assert_eq!(panic_message(&*opaque), "non-text panic payload");
    }
}
