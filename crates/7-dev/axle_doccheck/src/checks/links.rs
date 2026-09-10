//! Markdown links: the target exists, and the anchor on it exists.
//!
//! Runs over [`crate::corpus::Page::prose`], never the raw page. That is not
//! an optimisation — it is the check's correctness. Over raw text a link
//! scanner reports the Axle expressions `i32[100](42)` and `i8[N](v)`, both
//! real lines of `.claude/docs`, as links to `42` and `v`. Ten such phantoms
//! were the entire "broken link" population of a tree that in fact has none.
//!
//! A **directory** target resolves. `[`language/`](language/)` is a page
//! saying "the pages under here", and pointing a reader at a folder that
//! exists is a reference that works. Only a target that resolves to nothing
//! at all is a finding.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::corpus::{slug, Page};
use crate::report::{Finding, Rule};
use crate::Scan;

/// Check every link on every page. Returns the findings and how many links
/// were examined, so a run that examined none cannot read as a clean one.
pub fn check(scan: &Scan) -> (Vec<Finding>, usize) {
    let mut findings = Vec::new();
    let mut examined = 0usize;
    for page in &scan.pages {
        for (offset, target) in links_of(page) {
            // An external URL is nothing this tool can decide, so it is not
            // counted either: `examined` is the number of references the run
            // actually settled, and inflating it would soften the one reading
            // that tells a vacuous run from a clean one.
            if is_external(&target) {
                continue;
            }
            examined += 1;
            let line = page.line_of(offset);
            let (path_part, anchor) = split_anchor(&target);
            if path_part.is_empty() {
                // A same-page anchor: `#some-heading`.
                verify_anchor(scan, page, page, anchor, &target, line, &mut findings);
                continue;
            }
            let resolved = resolve(page.dir(), path_part);
            if !resolved.exists() {
                if scan.exceptions.permits(Rule::DeadLink, &page.rel, &target) {
                    continue;
                }
                findings.push(Finding::new(
                    Rule::DeadLink,
                    &page.rel,
                    line,
                    &target,
                    suggest(scan, path_part),
                ));
                continue;
            }
            if anchor.is_empty() {
                continue;
            }
            let Some(dest) = scan.pages.iter().find(|p| p.path == resolved) else {
                continue;
            };
            verify_anchor(scan, page, dest, anchor, &target, line, &mut findings);
        }
    }
    (findings, examined)
}

fn verify_anchor(
    scan: &Scan,
    from: &Page,
    dest: &Page,
    anchor: &str,
    wrote: &str,
    line: usize,
    findings: &mut Vec<Finding>,
) {
    let wanted = slug(anchor);
    if wanted.is_empty() || dest.anchors.iter().any(|a| a == &wanted) {
        return;
    }
    if scan.exceptions.permits(Rule::DeadAnchor, &from.rel, wrote) {
        return;
    }
    let near = dest
        .anchors
        .iter()
        .find(|a| a.contains(&wanted) || wanted.contains(a.as_str()))
        .map(|a| format!("`{}` carries `#{a}`", dest.rel))
        .unwrap_or_else(|| format!("`{}` carries no heading of that name", dest.rel));
    findings.push(Finding::new(Rule::DeadAnchor, &from.rel, line, wrote, near));
}

/// `(byte offset of the target, target)` for every link written on the page.
pub fn links_of(page: &Page) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for c in inline_re().captures_iter(&page.prose) {
        if let Some(m) = c.get(1) {
            out.push((m.start(), m.as_str().to_string()));
        }
    }
    for c in reference_re().captures_iter(&page.prose) {
        if let Some(m) = c.get(1) {
            out.push((m.start(), m.as_str().to_string()));
        }
    }
    out
}

fn is_external(target: &str) -> bool {
    let t = target.trim_start();
    t.starts_with("http://")
        || t.starts_with("https://")
        || t.starts_with("mailto:")
        || t.starts_with("data:")
        || t.starts_with("//")
}

/// Split `page.md#anchor` into its two halves; either may be empty.
fn split_anchor(target: &str) -> (&str, &str) {
    match target.split_once('#') {
        Some((p, a)) => (p, a),
        None => (target, ""),
    }
}

/// Resolve a link target against the linking page's directory, decoding the
/// one escape that appears in practice.
fn resolve(dir: &Path, target: &str) -> PathBuf {
    let decoded = target.replace("%20", " ");
    normalise(&dir.join(decoded))
}

/// Collapse `.` and `..` textually — `Path::canonicalize` would need the file
/// to exist, which is exactly what is in question.
fn normalise(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in p.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A page elsewhere in the corpus with the same file name is almost always
/// what the author meant, so the finding names it rather than the problem.
fn suggest(scan: &Scan, target: &str) -> String {
    let name = Path::new(target)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(target);
    let hit = scan
        .pages
        .iter()
        .find(|p| p.path.file_name().and_then(|n| n.to_str()) == Some(name));
    match hit {
        Some(p) => format!("a file of that name exists: `{}`", p.rel),
        None => "no file and no directory at that target".to_string(),
    }
}

fn inline_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new("\\]\\(([^)\\s]+)(?:\\s+\"[^\"]*\")?\\)")
            .expect("the pattern is a compile-time literal of this crate")
    })
}

fn reference_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r"(?m)^\[[^\]]+\]:\s*(\S+)")
            .expect("the pattern is a compile-time literal of this crate")
    })
}

/// The corpus pages `page` links to, as their relative paths.
///
/// A link to a **directory** reaches every page directly inside it: that is
/// what a reader following `](language/)` sees, so modelling it as reaching
/// nothing would report a dozen well-linked pages as unreachable.
pub fn outgoing_pages<'a>(
    page: &Page,
    index: &std::collections::BTreeMap<&std::path::PathBuf, &'a Page>,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    for (_, target) in links_of(page) {
        if is_external(&target) {
            continue;
        }
        let (path_part, _) = split_anchor(&target);
        if path_part.is_empty() {
            continue;
        }
        let resolved = resolve(page.dir(), path_part);
        if let Some(hit) = index.get(&resolved) {
            out.push(hit.rel.as_str());
            continue;
        }
        if resolved.is_dir() {
            out.extend(
                index
                    .values()
                    .filter(|p| p.path.parent() == Some(resolved.as_path()))
                    .map(|p| p.rel.as_str()),
            );
        }
    }
    out
}
