//! Backticked repository paths, and the `file.rs:120` line references beside
//! them.
//!
//! Only spans rooted at a directory the repository actually has —
//! `crates/`, `tools/`, `tests/`, `docs/`, `web/`, `.claude/`, `.github/` —
//! are candidates. That prefix list is what makes the check closed: a span
//! that starts with one of them is unambiguously claiming a file exists,
//! while `foo/bar` in prose is claiming nothing.
//!
//! A span carrying a placeholder (`<area>`, `*`, `…`, `{a,b}`) is a *shape*,
//! not a path, and is skipped — reporting one would teach authors to stop
//! writing the shapes, which are how a page describes a family of files.
//!
//! A `path:120` suffix is checked against the file's real length. This is the
//! reference that rots fastest and most invisibly: the file still exists, the
//! line still exists, and it is simply no longer the line that was meant. The
//! check catches only the half that is mechanically decidable — a line number
//! past the end of the file — which is the half that is certainly wrong.

use crate::report::{Finding, Rule};
use crate::Scan;
use regex::Regex;
use std::sync::OnceLock;

/// Repository roots a backticked path may claim. Anything else is prose.
const ROOTS: [&str; 7] = [
    "crates/", "tools/", "tests/", "docs/", "web/", ".claude/", ".github/",
];

/// Characters that mark a span as a shape rather than a path.
const PLACEHOLDERS: [char; 7] = ['*', '<', '>', '{', '}', '…', '?'];

pub fn check(scan: &Scan) -> (Vec<Finding>, usize) {
    let mut findings = Vec::new();
    let mut examined = 0usize;
    for page in &scan.pages {
        for (offset, span) in &page.code_spans {
            let Some(candidate) = as_path_claim(span) else {
                continue;
            };
            examined += 1;
            let line = page.line_of(*offset);
            let (path, wanted_line) = split_line_ref(candidate);
            let full = scan.repo.join(path);
            if !full.exists() {
                if scan.exceptions.permits(Rule::DeadPath, &page.rel, span) {
                    continue;
                }
                findings.push(Finding::new(
                    Rule::DeadPath,
                    &page.rel,
                    line,
                    span,
                    "ce chemin n'existe pas dans le dépôt".to_string(),
                ));
                continue;
            }
            let Some(n) = wanted_line else { continue };
            let Ok(text) = std::fs::read_to_string(&full) else {
                continue;
            };
            let have = text.lines().count();
            if n <= have {
                continue;
            }
            if scan.exceptions.permits(Rule::DeadLineRef, &page.rel, span) {
                continue;
            }
            findings.push(Finding::new(
                Rule::DeadLineRef,
                &page.rel,
                line,
                span,
                format!("`{path}` ne compte que {have} lignes"),
            ));
        }
    }
    (findings, examined)
}

/// The path a span claims, if it claims one.
fn as_path_claim(span: &str) -> Option<&str> {
    let s = span.trim();
    if !ROOTS.iter().any(|r| s.starts_with(r)) {
        return None;
    }
    if s.contains(PLACEHOLDERS) {
        return None;
    }
    // A span holding several words is prose that happens to open with a path;
    // the path itself is checked wherever it is written alone.
    if s.split_whitespace().count() != 1 {
        return None;
    }
    let trimmed = s.trim_end_matches(['.', ',', ')']);
    Some(strip_symbol_suffix(trimmed))
}

/// Drop a trailing `::Symbol` from `path/to/file.rs::TargetSpec`.
///
/// The pages use that form to name an item *inside* a file. The file half is
/// checkable and the item half is not — a Rust item name is an open set — so
/// the check takes the half it can decide rather than reporting the whole
/// reference as a path that does not exist.
fn strip_symbol_suffix(s: &str) -> &str {
    match s.find("::") {
        Some(at) => &s[..at],
        None => s,
    }
}

/// Split a trailing `:120` or `:120-140` off a path reference.
fn split_line_ref(s: &str) -> (&str, Option<usize>) {
    match line_re().captures(s) {
        Some(c) => {
            let path = c.get(1).map_or(s, |m| m.as_str());
            let n = c.get(2).and_then(|m| m.as_str().parse::<usize>().ok());
            (path, n)
        }
        None => (s, None),
    }
}

fn line_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r"^(.+?):(\d+)(?:-\d+)?$")
            .expect("the pattern is a compile-time literal of this crate")
    })
}
