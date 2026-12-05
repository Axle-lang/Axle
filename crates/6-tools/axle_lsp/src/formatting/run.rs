//! Run one formatting request: config, format, diff, select.
//!
//! Pure over an owned [`FormatRequest`] — no document lock, no client — so the
//! handler can run it on a blocking thread and the tests can run it directly.

use axle_fmt::{format_checked, FormatBudget, Outcome, Refusal};

use super::edits::{hunks_between, Hunk};
use super::request::{FormatOutcome, FormatRefusal, FormatRequest};

/// Format the request's buffer and answer with the minimal edits.
pub fn format_document(request: &FormatRequest) -> FormatOutcome {
    let config = match request.client.config_for(request.path.as_deref()) {
        Ok(config) => config,
        Err(refusal) => return FormatOutcome::Refused(refusal),
    };
    let formatted = match format_checked(&request.text, &config, &FormatBudget::default()) {
        Outcome::Unchanged => return FormatOutcome::Unchanged,
        Outcome::Changed(done) => done.text,
        Outcome::Refused(Refusal::Source(errors)) => {
            return FormatOutcome::Refused(FormatRefusal::from_source_errors(&errors))
        }
        Outcome::Refused(refusal) => {
            return FormatOutcome::Refused(FormatRefusal::Unproven {
                message: refusal.to_string(),
            })
        }
    };
    let selection = match request.selection_bytes() {
        Ok(selection) => selection,
        Err(refusal) => return FormatOutcome::Refused(refusal),
    };
    let hunks: Vec<Hunk> = hunks_between(&request.text, &formatted)
        .into_iter()
        .filter(|hunk| hunk.belongs_to(selection.as_ref()))
        .collect();
    if hunks.is_empty() {
        return FormatOutcome::Unchanged;
    }
    let edits: Result<Vec<_>, _> = hunks
        .iter()
        .map(|hunk| hunk.text_edit(&request.rope, &formatted))
        .collect();
    match edits {
        Ok(edits) => FormatOutcome::Edits(edits),
        Err(refusal) => FormatOutcome::Refused(refusal),
    }
}
