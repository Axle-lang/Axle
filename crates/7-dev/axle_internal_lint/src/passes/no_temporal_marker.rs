//! CONV-031 — no comment carries a temporal or process marker.
//!
//! `TODO`, `FIXME`, `for now`, `in this commit`, `a future PR`, an audit tag, a
//! sprint id. Each rots: the audit is gone in three months, "for now" outlives
//! whatever it deferred, and a reader has no way to tell a live note from a
//! dead one. The code describes what **is**. A live note belongs in the
//! project's open-work ledger, where it can be closed.
//!
//! # A text rule that knows where production is
//!
//! `syn` discards `//` comments, so this one reads the source. What it takes
//! from the tree is the part a line scanner has to guess: which lines are test
//! code. The guess fails in the expensive direction — a model that stops at the
//! *first* `#[cfg(test)]` hides every production line resuming below it — and
//! `production_lines` answers it from the exact span of each test-gated item
//! instead.
//!
//! # The permanent rule ids are not markers
//!
//! `R-01`…`R-09` are the architecture's layering rules and name nothing dated.
//! They match the shape of an audit tag, so they are removed from the line
//! before it is tested — removed, not used to skip the line: a comment carrying
//! both `R-04` and a real `TODO` must still be reported, and dropping any line
//! that mentions one would silence it.

use super::Pass;
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct NoTemporalMarker;

/// The two crates whose *subject* is the markers: they carry the vocabulary in
/// order to forbid it, so reporting them would be reporting the rule.
///
/// Everything else in the workspace is read: a marker rots the same in the
/// parser, the runtime or the LSP as in sema, so a list of crates to scan would
/// only be a list of crates to miss.
const SKIP_CRATES: &[&str] = &["axle_internal_lint", "axle_doccheck"];

/// Markers matched without regard to case: prose, written as prose.
const CASE_INSENSITIVE: &[&str] = &["in this commit", "a future pr", "future prs", "for now"];

/// Markers matched as written: an all-caps tag is a tag, and `todo` inside
/// `todo_list` is a name.
const CASE_SENSITIVE: &[&str] = &["TODO", "FIXME", "XXX", "WIP"];

/// The permanent layering rule ids, which look like an audit tag and are not.
const PERMANENT: &[&str] = &[
    "R-01", "R-02", "R-03", "R-04", "R-05", "R-06", "R-07", "R-08", "R-09",
];

impl Pass for NoTemporalMarker {
    fn rule(&self) -> Rule {
        Rule::TemporalMarker
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name().is_some_and(|c| SKIP_CRATES.contains(&c)) {
                continue;
            }
            for (line, text) in file.production_lines() {
                let Some(comment) = comment_of(text) else {
                    continue;
                };
                let Some(found) = marker_in(comment) else {
                    continue;
                };
                report.push(Finding {
                    rule: Rule::TemporalMarker,
                    file: file.path.clone(),
                    line,
                    found: found.to_string(),
                    remedy: "describe the current state as definitive. A live note — a \
                             deadline, a planned follow-up, an audit item — belongs in \
                             the project's open-work ledger, where it can be closed, \
                             rather than dated into the code (CONV-031)"
                        .to_string(),
                });
            }
        }
    }
}

/// The comment part of a line, or `None` when there is none.
///
/// A `//` inside a string literal is not a comment, and the rule's own
/// vocabulary — a URL, a doc example — lives in those. Scanned character by
/// character rather than split on the first `//`, so `"https://x"` does not
/// make the rest of the line a comment.
fn comment_of(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        // A character literal holding a quote opens no string, and reading it
        // as one would hide the comment that follows on the same line.
        if !in_string {
            if let Some(len) = quote_char_literal_at(bytes, i) {
                i += len;
                continue;
            }
        }
        match bytes[i] {
            b'\\' if in_string => escaped = !escaped,
            b'"' if !escaped => in_string = !in_string,
            b'/' if !in_string && bytes.get(i + 1) == Some(&b'/') => return Some(&line[i..]),
            b'*' if !in_string && i > 0 && bytes[i - 1] == b'/' => return Some(&line[i - 1..]),
            _ => escaped = false,
        }
        i += 1;
    }
    None
}

/// The byte length of a character literal holding a double quote at `at`, or
/// `None` when none starts there. Both spellings are legal Rust and both carry
/// a quote that closes nothing. A `b`-prefixed byte literal needs no entry: the
/// `b` is an ordinary character here and the quote after it starts the same
/// shape.
fn quote_char_literal_at(bytes: &[u8], at: usize) -> Option<usize> {
    [&b"'\"'"[..], &b"'\\\"'"[..]]
        .into_iter()
        .find(|lit| bytes.get(at..at + lit.len()) == Some(*lit))
        .map(<[u8]>::len)
}

/// The marker a comment carries, if any.
fn marker_in(comment: &str) -> Option<&'static str> {
    let lowered = comment.to_ascii_lowercase();
    if let Some(m) = CASE_INSENSITIVE.iter().find(|m| lowered.contains(**m)) {
        return Some(m);
    }
    // The permanent ids are removed rather than used to skip the line, so a
    // comment carrying both `R-04` and a real marker is still reported.
    let mut stripped = comment.to_string();
    for id in PERMANENT {
        stripped = stripped.replace(id, "");
    }
    if let Some(m) = CASE_SENSITIVE.iter().find(|m| contains_word(&stripped, m)) {
        return Some(m);
    }
    shaped_tag(&stripped)
}

/// An audit / sprint / wave id, which names a moment rather than a fact.
///
/// Four shapes, each a tag this repository has actually carried: `audit B.7`,
/// `sprint-03`, `S4-9`, `C-06`. Written as a scan rather than as a pattern
/// because the alternative is a regex dependency for six lines, and because the
/// shapes are what the reader needs to see.
fn shaped_tag(text: &str) -> Option<&'static str> {
    let lowered = text.to_ascii_lowercase();
    for (prefix, label) in [
        ("audit ", "an audit id"),
        ("sprint", "a sprint id"),
        ("vague ", "a wave id"),
        ("vague-", "a wave id"),
    ] {
        if let Some(rest) = lowered.split(prefix).nth(1) {
            let next = rest.trim_start_matches(|c: char| c.is_ascii_uppercase() || c == '-');
            if next.starts_with(|c: char| c.is_ascii_digit()) {
                return Some(label);
            }
        }
    }
    let b = text.as_bytes();
    for i in 0..b.len() {
        let bounded = |end: usize| {
            (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_'))
                && (end >= b.len() || !(b[end].is_ascii_alphanumeric() || b[end] == b'_'))
        };
        // `B7.2` and `S4-9` — a capital, a digit, a separator, a digit.
        if i + 4 <= b.len()
            && b[i].is_ascii_uppercase()
            && b[i + 1].is_ascii_digit()
            && (b[i + 2] == b'.' || b[i + 2] == b'-')
            && b[i + 3].is_ascii_digit()
        {
            let mut end = i + 4;
            while end < b.len() && b[end].is_ascii_digit() {
                end += 1;
            }
            if bounded(end) {
                return Some("an audit id");
            }
        }
        // `C-06` — a capital, a dash, two digits.
        if i + 4 <= b.len()
            && b[i].is_ascii_uppercase()
            && b[i + 1] == b'-'
            && b[i + 2].is_ascii_digit()
            && b[i + 3].is_ascii_digit()
            && bounded(i + 4)
        {
            return Some("an audit id");
        }
    }
    None
}

/// Whether `text` holds `word` with no identifier character either side, so
/// `TODO` is a tag and `TODOS_FILE` is a name.
fn contains_word(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    text.match_indices(word).any(|(i, _)| {
        let before = i == 0 || !is_ident(bytes[i - 1]);
        let after = i + word.len() >= bytes.len() || !is_ident(bytes[i + word.len()]);
        before && after
    })
}
