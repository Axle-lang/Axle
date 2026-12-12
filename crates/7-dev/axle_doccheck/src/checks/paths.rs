//! Backticked repository paths, and the `file.rs:120` line references beside
//! them.
//!
//! Only spans rooted at a directory the repository actually has —
//! `crates/`, `tools/`, `tests/`, `docs/`, `web/`, `.claude/`, `.github/` —
//! are candidates. That prefix list is what makes the check closed: a span
//! that starts with one of them is unambiguously claiming a file exists,
//! while `foo/bar` in prose is claiming nothing.
//!
//! A span carrying a placeholder (`<area>`, `*`, `…`, `{name}`) is a *shape*,
//! not a path, and is skipped — reporting one would teach authors to stop
//! writing the shapes, which are how a page describes a family of files.
//!
//! A brace list is not a placeholder: `src/{a, b}` names two siblings, and
//! each is a claim of its own ([`brace_list`]). An alternative that is itself
//! a placeholder (`{a, …}`) is skipped and the others are still held.
//!
//! A `path:120` suffix is checked against the file's real length. This is the
//! reference that rots fastest and most invisibly: the file still exists, the
//! line still exists, and it is simply no longer the line that was meant. The
//! check catches only the half that is mechanically decidable — a line number
//! past the end of the file — which is the half that is certainly wrong.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use super::brace_list;
use crate::corpus::Page;
use crate::report::{Finding, Rule};
use crate::{slash_separated, Scan};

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
fn resolve(scan: &Scan, tree: &SourceTree, page: &Page, path: &str) -> PathBuf {
    let repo_relative = scan.repo.join(path);
    if scan.exists(&repo_relative) {
        return repo_relative;
    }
    if let Some(dir) = crate_dir_of(&page.rel) {
        let from_crate = scan.repo.join(dir).join(path);
        if scan.exists(&from_crate) {
            return from_crate;
        }
    }
    // A rootless source path is written from inside *some* tree — a crate's
    // `src/`, a program's, an example's. The question it asks is whether it
    // names anything at all, so it is looked up among the tails of every path
    // the repository keeps sources under before it is reported.
    match tree.get(scan).get(path) {
        Some(found) => found.clone(),
        None => repo_relative,
    }
}

/// Every path the repository keeps sources under, indexed by each of its tails.
///
/// A rootless path carries no base — `mem/index/gep.rs` is written from a page
/// describing `axle_codegen_lowering/src/`, so it is relative to the folder the surrounding
/// prose is about, not to the crate. The only decidable question left is
/// whether it names a file *somewhere* here, which is a lookup by tail: every
/// path is filed under itself and under what follows each `/`. A path that
/// names nothing anywhere is the one worth reporting: it is either stale, or it
/// was never in this repository.
///
/// Built once per run and only if a reference needs it. It skips what a
/// checkout does not carry — an agent's worktree holds a whole copy of the
/// repository, and walking it once per unresolved reference is what made the
/// check take minutes.
struct SourceTree {
    tails: OnceCell<HashMap<String, PathBuf>>,
}

impl SourceTree {
    fn new() -> Self {
        Self {
            tails: OnceCell::new(),
        }
    }

    fn get(&self, scan: &Scan) -> &HashMap<String, PathBuf> {
        self.tails.get_or_init(|| {
            let mut tails = HashMap::new();
            for group in ["crates", "tests", "docs", "examples", ".claude"] {
                index_tails(scan, Path::new(group), &mut tails);
            }
            tails
        })
    }
}

/// File every tracked entry under `rel` (repository-relative) by its tails,
/// the first one found keeping a tail.
fn index_tails(scan: &Scan, rel: &Path, tails: &mut HashMap<String, PathBuf>) {
    let Ok(entries) = fs::read_dir(scan.repo.join(rel)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "target" || name.starts_with('.') && name != ".claude" {
            continue;
        }
        let child = rel.join(&name);
        let key = slash_separated(&child);
        if scan.untracked.covers(&key) {
            continue;
        }
        let full = scan.repo.join(&child);
        let mut tail = key.as_str();
        loop {
            tails
                .entry(tail.to_string())
                .or_insert_with(|| full.clone());
            match tail.split_once('/') {
                Some((_, rest)) => tail = rest,
                None => break,
            }
        }
        if entry.path().is_dir() {
            index_tails(scan, &child, tails);
        }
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

/// Extensions that make a rootless span a source path rather than prose.
const SOURCE_EXTENSIONS: [&str; 2] = [".rs", ".axle"];

/// Characters that mark a span as a shape rather than a path. A brace is one
/// only when [`brace_list::expand`] left it standing.
const PLACEHOLDERS: [char; 8] = ['*', '<', '>', '{', '}', '…', '?', '$'];

/// Heads that name *a* module rather than *this* one — the names Rust's own
/// documentation uses when it writes a path shape, and a build variable that
/// only exists during a build.
const DEMONSTRATIVE_HEADS: [&str; 5] = ["foo", "bar", "baz", "qux", "x"];

pub fn check(scan: &Scan) -> (Vec<Finding>, usize) {
    let mut findings = Vec::new();
    let mut examined = 0usize;
    let tree = SourceTree::new();
    for page in &scan.pages {
        let claims = page.code_spans.iter().flat_map(|(offset, span)| {
            brace_list::expand(span.trim())
                .into_iter()
                .map(move |named| (*offset, span, named))
        });
        for (offset, span, named) in claims {
            let Some(candidate) = as_path_claim(&named) else {
                continue;
            };
            examined += 1;
            let line = page.line_of(offset);
            let (path, wanted_line) = split_line_ref(candidate);
            let full = resolve(scan, &tree, page, path);
            if !scan.exists(&full) {
                if scan.exceptions.permits(Rule::DeadPath, &page.rel, span) {
                    continue;
                }
                findings.push(Finding::new(
                    Rule::DeadPath,
                    &page.rel,
                    line,
                    span,
                    dead_path_fix(span, path),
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

/// What a dead path is told: the one alternative that is dead when the span
/// is a list, since the span alone does not say which.
fn dead_path_fix(span: &str, path: &str) -> String {
    match span.contains('{') {
        true => format!("no such path in the repository: `{path}`"),
        false => "no such path in the repository".to_string(),
    }
}

/// The path a span claims, if it claims one.
fn as_path_claim(span: &str) -> Option<&str> {
    let s = span.trim();
    let rooted = ROOTS.iter().any(|r| s.starts_with(r));
    // A source path written from inside a crate carries no root, because its
    // author was addressing their own tree — `concurrency/frame_pool.rs`. A
    // rootless path would otherwise read as prose, and a folder move could
    // then leave it dead with nothing to say so.
    let head = s.split('/').next().unwrap_or(s);
    let relative = !rooted
        && s.contains('/')
        && SOURCE_EXTENSIONS.iter().any(|e| s.ends_with(e))
        // A head Rust's own documentation uses to name *a* module rather than
        // this one, and a path carrying `..`, are shapes of a layout rather
        // than citations to a file.
        && !DEMONSTRATIVE_HEADS.contains(&head)
        && !s.contains("..");
    if !rooted && !relative {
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

/// Drop a trailing `::Symbol` from `path/to/file.rs::Target`.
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
