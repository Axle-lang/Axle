//! CONV-031 — a comment never points at the process documents.
//!
//! Why a decision holds belongs in the comment, in its own words; where the
//! work is tracked belongs in the commit message. A pointer to the tracking — a
//! `.claude/…` path, a `CLAUDE.md` rule, a `§N` section — rots the day the
//! entry closes or the note moves, and rots silently: nothing goes red, and a
//! reader follows it to a file that no longer says it. A reason that survives
//! only behind a pointer was not a reason yet.
//!
//! # What this rule leaves alone
//!
//! `ledger` and `audit` are mechanism words in this tree — the release ledger
//! an owned local is filed in, the ownership ledger, "one audited place" — so a
//! rule on either would report the mechanism instead of the pointer. The dated
//! ids (`audit B.7`, `sprint-03`, `S4-9`) are [`super::no_temporal_marker`]'s:
//! it already knows their shapes, and a second vocabulary would be a second
//! thing to keep in step.
//!
//! # Two readings of a line
//!
//! A line carrying a comment is read through it, so the vocabulary inside a
//! string literal on the same line is not taken for prose. A line carrying none
//! is read whole, for the *named documents* alone: that is how a pointer
//! arrives through code rather than through a comment — a directory named in a
//! string literal, which a comment reader would miss entirely.

use super::comments::comment_of;
use super::Pass;
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct NoProcessPointer;

/// The crates whose *subject* is the process documents: they spell those paths
/// in order to check them, so reporting them would be reporting the rule.
const SKIP_CRATES: &[&str] = &["axle_internal_lint", "axle_doccheck"];

/// The named documents, matched without regard to case, each with the label a
/// finding prints. `claude` covers both spellings the tree has carried — a
/// `.claude/…` path and a `CLAUDE.md` rule citation.
const NAMED_DOCUMENTS: &[(&str, &str)] = &[
    ("claude", "a project-instructions document"),
    ("roadmap", "the open-work ledger"),
];

impl Pass for NoProcessPointer {
    fn rule(&self) -> Rule {
        Rule::ProcessDocumentPointer
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name().is_some_and(|c| SKIP_CRATES.contains(&c)) {
                continue;
            }
            for (line, text) in file.production_lines() {
                let Some(found) = pointer_in(text) else {
                    continue;
                };
                report.push(Finding {
                    rule: Rule::ProcessDocumentPointer,
                    file: file.path.clone(),
                    line,
                    found: found.to_string(),
                    remedy: "in its own words, in the comment: the invariant that makes \
                             the code right. Where the work is tracked belongs in the \
                             commit message, which is where a pointer can be closed \
                             (CONV-031)"
                        .to_string(),
                });
            }
        }
    }
}

/// The process document a source line points at, if any.
fn pointer_in(text: &str) -> Option<&'static str> {
    let (scanned, prose) = match comment_of(text) {
        Some(comment) => (comment, true),
        None => (text, false),
    };
    let lowered = scanned.to_ascii_lowercase();
    if let Some(label) = NAMED_DOCUMENTS
        .iter()
        .find(|(marker, _)| lowered.contains(marker))
        .map(|(_, label)| *label)
    {
        return Some(label);
    }
    if prose && section_reference(scanned) {
        return Some("a section reference");
    }
    None
}

/// Whether `text` cites a section of a document of this repository.
///
/// The section sign is a bare number naming a part of a page here, which is the
/// pointer this rule is about. An `RFC 9110 §15.5.7` names a standard instead,
/// so a sign an `rfc` precedes on the same line is left alone — the one
/// reference shape that is not a pointer into the process.
fn section_reference(text: &str) -> bool {
    text.match_indices('\u{a7}')
        .any(|(at, _)| !text[..at].to_ascii_lowercase().contains("rfc"))
}
