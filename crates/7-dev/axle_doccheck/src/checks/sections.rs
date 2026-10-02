//! `§"Title"` — a prose reference naming a section of the page it points at.
//!
//! Distinct from `#anchor` links, which name a destination a reader can
//! follow. `§"…"` is how this corpus cross-references a *section* in running
//! prose — ``see destructors.md §"Arena objects"`` — and it fails the way a
//! link does when the section is renamed or split away, except that nothing
//! renders it and nothing followed it: the text still reads, and the reader it
//! sends lands on a page that says something else.
//!
//! **Which page it points at** is read from the paragraph holding the
//! reference: every corpus page the paragraph links to is a candidate, and so
//! is the page the reference sits on. The second is not a fallback — a page
//! indexing its own sections writes `§"…"` with no link beside it, and a
//! reference to a sibling section whose paragraph happens to link elsewhere
//! still means this page.
//!
//! **What counts as a section** is [`crate::corpus::Page::sections`]: a real
//! heading, or a bold lead-in opening a paragraph. A reference resolves when
//! a candidate's anchor *starts with* it — the corpus quotes the head of a
//! title and drops the tail (`§"Execution model"` for `## Execution model:
//! one event loop per thread`).
//!
//! **The prose view locates a reference, the raw view supplies its text.**
//! Scanning `raw` would treat a `§"…"` written inside an inline code span — an
//! example, a quotation — as a live reference; scanning `prose` for the text
//! as well would blank a title's own inline code, and a reference quoting
//! ``§"A native `@link(symbol = …)` import is the same door"`` would name
//! nothing. So the match offsets come from `prose` and both the reference and
//! the anchors are read from `raw`: blanking preserves offsets and lengths, so
//! one index serves both views.

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::corpus::{normalise_anchor, Page};
use crate::report::{Finding, Rule};
use crate::Scan;

/// Check every `§"Title"` on every page. Returns the findings and how many
/// references were examined, so a run that examined none cannot read as a
/// clean one.
pub fn check(scan: &Scan) -> (Vec<Finding>, usize) {
    let mut findings = Vec::new();
    let mut examined = 0usize;
    for page in &scan.pages {
        for caps in section_re().captures_iter(&page.prose) {
            let (Some(whole), Some(title)) = (caps.get(0), caps.get(1)) else {
                continue;
            };
            examined += 1;
            // The prose view found it; the raw view spells it. Blanking keeps
            // offsets and lengths, so one range reads both.
            let (Some(quoted), Some(whole_raw)) = (
                page.raw.get(title.start()..title.end()),
                page.raw.get(whole.start()..whole.end()),
            ) else {
                continue;
            };
            let wanted = normalise_anchor(quoted);
            if wanted.is_empty() || names_a_section(scan, page, whole.start(), &wanted) {
                continue;
            }
            let line = page.line_of(whole.start());
            let wrote = whole_raw.replace('\n', " ");
            findings.push(Finding::new(
                Rule::DeadSection,
                &page.rel,
                line,
                &wrote,
                near_miss(scan, page, whole.start(), &wanted),
            ));
        }
    }
    (findings, examined)
}

/// Whether any page the reference can point at carries a section starting
/// with `wanted`.
fn names_a_section(scan: &Scan, page: &Page, at: usize, wanted: &str) -> bool {
    candidates(scan, page, at)
        .into_iter()
        .any(|c| c.sections.iter().any(|anchor| anchor.starts_with(wanted)))
}

/// The pages a reference at `at` may name: the page it sits on, plus every
/// corpus page its paragraph links to.
fn candidates<'a>(scan: &'a Scan, page: &'a Page, at: usize) -> Vec<&'a Page> {
    let mut out = vec![page];
    for lm in link_re().captures_iter(paragraph(&page.prose, at)) {
        let Some(target) = lm.get(1) else { continue };
        let target = target.as_str();
        if target.starts_with("http") {
            continue;
        }
        // The fragment names a place *within* the target; this check compares
        // page paths, so it is dropped rather than joined onto one — a link
        // written `page.md#section` still links to `page.md`.
        let target = target.split('#').next().unwrap_or(target);
        if target.is_empty() {
            continue;
        }
        let resolved = normalise(&page.dir().join(target.replace("%20", " ")));
        if let Some(hit) = scan.pages.iter().find(|p| p.path == resolved) {
            out.push(hit);
        }
    }
    out
}

/// The paragraph holding byte `at`: from the blank line before it to the
/// blank line after.
fn paragraph(text: &str, at: usize) -> &str {
    let start = text[..at].rfind("\n\n").map_or(0, |i| i + 2);
    let end = text[at..].find("\n\n").map_or(text.len(), |i| at + i);
    &text[start..end]
}

/// Collapse `.` and `..` textually, as [`crate::checks::links`] does: the
/// target may not exist, which is exactly what is not in question here.
fn normalise(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in p.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The candidate section whose text shares a run with `wanted`, named for the
/// repair. A renamed section usually keeps most of its words, so the finding
/// can point at the one that replaced it rather than only at the problem.
fn near_miss(scan: &Scan, page: &Page, at: usize, wanted: &str) -> String {
    let head = wanted.split_whitespace().next().unwrap_or(wanted);
    let hit = candidates(scan, page, at).into_iter().find_map(|c| {
        c.sections
            .iter()
            .find(|a| a.contains(head))
            .map(|a| format!("`{}` carries `{a}`", c.rel))
    });
    hit.unwrap_or_else(|| "no candidate page carries a section of that name".to_string())
}

fn section_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new("§\"([^\"]+)\"").expect("the pattern is a compile-time literal of this crate")
    })
}

fn link_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new("\\]\\(([^)\\s]+)(?:\\s+\"[^\"]*\")?\\)")
            .expect("the pattern is a compile-time literal of this crate")
    })
}
