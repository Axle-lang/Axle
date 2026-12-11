//! Rendering the decision journal to the artefact `--emit=decisions` writes.
//!
//! The journal is produced while sema runs — [`Decision`]s are filed through
//! `axle_hir_core::decision::record`, which does nothing unless a recorder is live —
//! so the CLI opens one around the analysis and hands the log here. A refusal
//! prints the premise that was missing *and* what would supply it: that half is
//! why the journal exists, and a dump that stopped at "declined" would send the
//! reader back to the pass's source.
//!
//! The token in parentheses — `applied(StaticRangeBelowLength)`,
//! `declined(BodyTooLarge)` — is a variant's **machine name**: the stable
//! identifier the `Reason` / `Blocker` enum fixes and a query or a test matches
//! on. It is not a human phrase and is not meant to be read as one; a parallel
//! label per variant would be a second vocabulary to keep in step with the
//! enum, and the readable half is already beside it — a refusal prints
//! `Blocker::what_would_unblock` after the em dash.

use std::fmt::Write as _;

use axle_hir_core::decision::{Decision, Outcome};

/// One record per line, in the order the passes filed them.
///
/// Order is the pass sequence, not a sort: a reader following a refusal wants
/// the chain that reached it, and the schedule is what produced that chain.
pub(crate) fn render(log: &[Decision]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# decision journal — {} record(s)", log.len());
    for d in log {
        let site = match (d.node, d.function) {
            (Some(node), _) => format!("node {}", node.0),
            (None, Some(function)) => format!("function {}", function.0),
            (None, None) => "-".to_string(),
        };
        match d.outcome {
            Outcome::Applied(reason) => {
                let _ = writeln!(
                    out,
                    "{} [{}] {} applied({reason:?}): {}",
                    d.pass,
                    d.subject.label(),
                    site,
                    d.detail
                );
            }
            Outcome::Declined(blocker) => {
                let _ = writeln!(
                    out,
                    "{} [{}] {} declined({blocker:?}) — {}: {}",
                    d.pass,
                    d.subject.label(),
                    site,
                    blocker.what_would_unblock(),
                    d.detail
                );
            }
        }
    }
    out
}
