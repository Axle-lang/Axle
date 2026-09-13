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

use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

use regex::Regex;

use crate::corpus::Page;
use crate::report::{Finding, Rule};
use crate::Scan;

/// Repository roots a backticked path may claim. Anything else is prose.
const ROOTS: [&str; 7] = [
    "crates/", "tools/", "tests/", "docs/", "web/", ".claude/", ".github/",
];

/// Where a written path resolves from.
///
/// Repository-relative first, which is how a documentation page addresses the
/// tree. A comment inside a crate addresses its own crate too: a path written
/// there and starting at that crate's own `tests` directory means exactly what
/// its author meant, and reporting it as missing would be reporting the
/// reader's convention back at them. So the crate directory is tried second,
/// and only for a page that lives in one.
fn resolve(scan: &Scan, page: &Page, path: &str) -> PathBuf {
    let repo_relative = scan.repo.join(path);
    if scan.exists(&repo_relative) {
        return repo_relative;
    }
    match crate_dir_of(&page.rel) {
        Some(dir) => scan.repo.join(dir).join(path),
        None => repo_relative,
    }
}

/// `crates/<layer>/<crate>` for a page that sits inside one.
fn crate_dir_of(rel: &str) -> Option<String> {
    let mut parts = rel.split('/');
    let crates = parts.next()?;
    if crates != "crates" {
        return None;
    }
    let layer = parts.next()?;
    let krate = parts.next()?;
    parts.next()?;
    Some(format!("{crates}/{layer}/{krate}"))
}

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
            let full = resolve(scan, page, path);
            if !scan.exists(&full) {
                if scan.exceptions.permits(Rule::DeadPath, &page.rel, span) {
                    continue;
                }
                findings.push(Finding::new(
                    Rule::DeadPath,
                    &page.rel,
                    line,
                    span,
                    "no such path in the repository".to_string(),
                ));
                continue;
            }
            let Some(n) = wanted_line else { continue };
            let Ok(text) = fs::read_to_string(&full) else {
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
                format!("`{path}` has only {have} lines"),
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
