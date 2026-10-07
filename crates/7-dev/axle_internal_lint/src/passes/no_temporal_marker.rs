//! CONV-031 — no comment carries a temporal or process marker.
//!
//! `TODO`, `FIXME`, `for now`, `in this commit`, `a future PR`, an audit tag, a
//! sprint id. Each rots: the audit is gone in three months, "for now" outlives
//! whatever it deferred, and a reader has no way to tell a live note from a
//! dead one. The code describes what **is**; a live note belongs where the
//! project tracks its open work, where it can be closed.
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
            // State crosses lines safely: no comment or string can be open across
            // a skipped `#[cfg(test)]` item, which is real Rust.
            let mut scan = CommentScan::new();
            for (line, text) in file.production_lines() {
                let Some(found) = scan.comments_of(text).into_iter().find_map(marker_in) else {
                    continue;
                };
                report.push(Finding {
                    rule: Rule::TemporalMarker,
                    file: file.path.clone(),
                    line,
                    found: found.to_string(),
                    remedy: "describe the current state as definitive. A live note — a \
                             deadline, a planned follow-up, an audit item — belongs \
                             where the project tracks its open work, where it can be \
                             closed, and not dated into the code (CONV-031)"
                        .to_string(),
                });
            }
        }
    }
}

/// Where the scan stands in the source at a line boundary.
#[derive(Debug, Clone, Copy)]
enum Lexical {
    Code,
    /// Inside a block comment, `depth` of them deep: Rust nests them, so the
    /// first `*/` closes only the innermost.
    Block {
        depth: usize,
    },
    /// Inside a string literal that a line ending did not close.
    Str,
    /// Inside a raw string closed by a quote and `hashes` hashes.
    RawStr {
        hashes: usize,
    },
}

/// Reads the comments of one line at a time, remembering what the line after it
/// begins inside.
///
/// The memory is why this is a value: a `/*` opened above makes the lines below
/// comment with no opener of their own, and a string running over a line ending
/// makes them data. Each line is scanned character by character rather than
/// split on the first `//`, so `"https://x"` starts no comment; raw strings are
/// read by their own delimiters.
struct CommentScan {
    state: Lexical,
}

impl CommentScan {
    const fn new() -> Self {
        Self {
            state: Lexical::Code,
        }
    }

    /// Every comment `line` carries, in order. A line can hold several: a block
    /// closed before another comment opens on the same line.
    ///
    /// The slices borrow from `line`, never from the scan.
    fn comments_of<'line>(&mut self, line: &'line str) -> Vec<&'line str> {
        let bytes = line.as_bytes();
        let mut found = Vec::new();
        // Where the block comment open at the end of the line began. A block
        // carried in from above begins at column zero.
        let mut block_start = 0;
        let mut i = 0;
        while i < bytes.len() {
            match self.state {
                Lexical::Block { depth } => {
                    if starts_at(bytes, i, b"*/") {
                        i += 2;
                        if depth <= 1 {
                            found.push(&line[block_start..i]);
                            self.state = Lexical::Code;
                        } else {
                            self.state = Lexical::Block { depth: depth - 1 };
                        }
                    } else if starts_at(bytes, i, b"/*") {
                        self.state = Lexical::Block { depth: depth + 1 };
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                Lexical::Str => {
                    match bytes.get(i).copied() {
                        Some(b'\\') => i += 1,
                        Some(b'"') => self.state = Lexical::Code,
                        _ => {}
                    }
                    i += 1;
                }
                Lexical::RawStr { hashes } => {
                    if starts_at(bytes, i, b"\"") && closes_raw_string(bytes, i, hashes) {
                        self.state = Lexical::Code;
                        i += hashes;
                    }
                    i += 1;
                }
                Lexical::Code => {
                    // A character literal holding a quote opens no string, and
                    // reading it as one would hide the comment that follows on
                    // the same line.
                    if let Some(len) = quote_char_literal_at(bytes, i) {
                        i += len;
                    } else if let Some(opening) = raw_string_opening_at(bytes, i) {
                        self.state = Lexical::RawStr {
                            hashes: opening.hashes,
                        };
                        i += opening.len;
                    } else if starts_at(bytes, i, b"//") {
                        found.push(&line[i..]);
                        return found;
                    } else if starts_at(bytes, i, b"/*") {
                        block_start = i;
                        self.state = Lexical::Block { depth: 1 };
                        i += 2;
                    } else {
                        if starts_at(bytes, i, b"\"") {
                            self.state = Lexical::Str;
                        }
                        i += 1;
                    }
                }
            }
        }
        if matches!(self.state, Lexical::Block { .. }) {
            found.push(&line[block_start..]);
        }
        found
    }
}

/// Whether `pattern` begins at byte `at`.
fn starts_at(bytes: &[u8], at: usize, pattern: &[u8]) -> bool {
    bytes
        .get(at..)
        .is_some_and(|rest| rest.starts_with(pattern))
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

/// The start of a raw string literal: `r`, its hashes and the opening quote.
struct RawStringOpening {
    hashes: usize,
    /// Bytes from the `r` through the opening quote.
    len: usize,
}

/// The raw string literal opening at `at`, or `None` when none does.
///
/// The `r` must start a token: `for"` and `bar#"` are an identifier followed by
/// something else. A `b` prefix (`br"…"`) is part of the token, so it is
/// skipped over when asking.
fn raw_string_opening_at(bytes: &[u8], at: usize) -> Option<RawStringOpening> {
    if bytes.get(at) != Some(&b'r') {
        return None;
    }
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let byte_before = |back: usize| at.checked_sub(back).and_then(|p| bytes.get(p)).copied();
    let starts_token = match byte_before(1) {
        None => true,
        Some(b'b') => byte_before(2).is_none_or(|c| !is_ident(c)),
        Some(c) => !is_ident(c),
    };
    if !starts_token {
        return None;
    }
    let rest = bytes.get(at + 1..)?;
    let hashes = rest.iter().take_while(|&&b| b == b'#').count();
    (rest.get(hashes) == Some(&b'"')).then_some(RawStringOpening {
        hashes,
        len: hashes + 2,
    })
}

/// Whether the quote at `at` is followed by the `hashes` hashes that close a
/// raw string.
fn closes_raw_string(bytes: &[u8], at: usize, hashes: usize) -> bool {
    (1..=hashes).all(|k| bytes.get(at + k) == Some(&b'#'))
}

/// The marker a comment carries, if any.
fn marker_in(comment: &str) -> Option<&'static str> {
    // A phrase ends at a word boundary, as a tag does: `for now` must not match
    // `for nowhere`, and a gate that reports those is a gate somebody silences.
    let lowered = comment.to_ascii_lowercase();
    if let Some(m) = CASE_INSENSITIVE.iter().find(|m| contains_word(&lowered, m)) {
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
        ("audit finding ", "an audit id"),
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
