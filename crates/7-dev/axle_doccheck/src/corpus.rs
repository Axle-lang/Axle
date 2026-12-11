//! Loading the documentation tree, and the one distinction every check rests
//! on: **prose is not code**.
//!
//! A markdown link scanner run over raw page text reports the Axle expressions
//! `i32[100](42)` and `i8[N](v)` as links to `42` and `v`. Both are real lines
//! of `docs/internal`, both sit inside inline code spans, and neither is a
//! reference to anything. A checker that flags them is a checker that gets
//! switched off, so the split is structural rather than a special case:
//!
//! * [`Page::prose`] is the page with every fenced block and inline code span
//!   **blanked to spaces of the same length** — the link and anchor scanners
//!   see only what a reader would follow.
//! * [`Page::code_spans`] is the complementary view: the inline spans alone,
//!   which is where a repository path or a compiler symbol is written.
//!
//! Blanking rather than deleting is what keeps the two views addressable by
//! the same byte offset, so a finding's line number is exact in either.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::report;

/// One markdown page, in the two views the checks need.
pub struct Page {
    pub path: PathBuf,
    /// Repository-relative, forward-slashed.
    pub rel: String,
    pub raw: String,
    /// Fenced blocks and inline code spans blanked out; offsets preserved.
    pub prose: String,
    /// `(byte offset of the content, content)` for every inline code span.
    pub code_spans: Vec<(usize, String)>,
    /// Anchor slugs this page offers, in GitHub's heading form.
    pub anchors: Vec<String>,
    /// The texts a `§"Title"` reference may name on this page — its headings
    /// and its bold lead-ins, normalised. See [`section_anchors`].
    pub sections: Vec<String>,
    /// Byte offset of the start of each line, for `line_of`.
    line_starts: Vec<usize>,
}

impl Page {
    /// 1-indexed line holding `offset`.
    pub fn line_of(&self, offset: usize) -> usize {
        match self.line_starts.binary_search(&offset) {
            Ok(i) => i + 1,
            Err(i) => i,
        }
    }

    /// The directory the page's relative links resolve against.
    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// The repository root a root-anchored link (`/crates/…`) resolves
    /// against: the page's path with its repository-relative part removed.
    pub fn repo(&self) -> &Path {
        self.path
            .ancestors()
            .nth(self.rel.split('/').count())
            .unwrap_or(Path::new("."))
    }

    /// Where a link target written on this page lands, fragment excluded. A
    /// leading `/` reads from the repository root, anything else from the
    /// page's directory; `%20` is the one escape that appears in practice.
    ///
    /// `.` and `..` are collapsed textually: `Path::canonicalize` would need
    /// the file to exist, which is exactly what is in question.
    pub fn resolve_link(&self, target: &str) -> PathBuf {
        let decoded = target.replace("%20", " ");
        let joined = match decoded.strip_prefix('/') {
            Some(from_root) => self.repo().join(from_root),
            None => self.dir().join(decoded),
        };
        let mut landed = PathBuf::new();
        for part in joined.components() {
            match part {
                Component::ParentDir => {
                    landed.pop();
                }
                Component::CurDir => {}
                other => landed.push(other.as_os_str()),
            }
        }
        landed
    }
}

/// Every `.md` under `root`, sorted, so a report is reproducible.
pub fn load_tree(repo: &Path, root: &Path) -> Vec<Page> {
    let mut files = Vec::new();
    collect_md(root, &mut files);
    files.sort();
    files.iter().filter_map(|p| load_page(repo, p)).collect()
}

/// The pages of `root` — a directory to walk, or a single `.md` file.
///
/// The file arm is not a convenience: [`load_tree`] opens `root` as a directory
/// and leaves empty when it is not, so a file root would read as scanned and be
/// silently skipped.
pub fn load_root(repo: &Path, root: &Path) -> Vec<Page> {
    if root.is_file() {
        return load_page(repo, root).into_iter().collect();
    }
    load_tree(repo, root)
}

fn collect_md(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_md(&p, out);
        } else if p.extension().is_some_and(|e| e == "md") {
            out.push(p);
        }
    }
}

fn load_page(repo: &Path, path: &Path) -> Option<Page> {
    let raw = fs::read_to_string(path).ok()?;
    Some(page_from_text(repo, path, raw.clone(), raw))
}

/// Build a page from `raw`, splitting `content` into the two views.
///
/// The two are the same string for a markdown page. They differ for a Rust
/// file, where `content` is the source with everything outside a comment
/// blanked: the blanking preserves every offset, so `raw` stays the text a
/// finding's line number is counted in while `content` is the only part a
/// check may read.
pub fn page_from_text(repo: &Path, path: &Path, raw: String, content: String) -> Page {
    let (prose, code_spans) = split_code(&content);
    let anchors = headings(&content, &prose);
    let sections = section_anchors(&content, &prose);
    let mut line_starts = vec![0usize];
    line_starts.extend(raw.match_indices('\n').map(|(i, _)| i + 1));
    Page {
        rel: report::rel(repo, path),
        path: path.to_path_buf(),
        raw,
        prose,
        code_spans,
        anchors,
        sections,
        line_starts,
    }
}

/// The texts a `§"Title"` reference may name on a page.
///
/// Two shapes anchor a section in this corpus, and a reference is written
/// against whichever the author used: an ATX **heading**, and a **bold
/// lead-in** (`**Two peeks, one per question.**`) opening a paragraph. The
/// second is a real anchor here rather than a sloppy reference — several
/// pages mark a sub-topic that way inside a longer section, and a reader
/// following the reference lands on the sentence either way.
///
/// `prose` decides which lines offer an anchor, so a `#` or a `**` inside a
/// fenced block — a shell comment, a glob — offers none. `raw` supplies the
/// text, for the reason [`headings`] does: a title written as inline code
/// (`` ## `Fma` — `a.fma(b, c)` ``) has its words blanked in the prose view,
/// and `§"Fma"` would name nothing.
fn section_anchors(raw: &str, prose: &str) -> Vec<String> {
    raw.lines()
        .zip(prose.lines())
        .filter_map(|(r, p)| {
            let t = p.trim_start();
            if t.starts_with('#') {
                return Some(r.trim_start().trim_start_matches('#').trim());
            }
            t.strip_prefix("**")?;
            r.trim_start().strip_prefix("**")?.split("**").next()
        })
        .map(normalise_anchor)
        .collect()
}

/// Fold an anchor text and a `§"…"` reference to the form they are compared
/// in: emphasis dropped, whitespace collapsed (a reference wraps across a
/// line like any prose), and the leading section number dropped — a page
/// numbered `## 5. The ledger` is referenced as `§"The ledger"`.
pub fn normalise_anchor(text: &str) -> String {
    let plain = text.replace(['*', '`'], "");
    let collapsed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let digits = collapsed
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .count();
    let (head, rest) = collapsed.split_at(digits);
    if head.ends_with('.') && rest.starts_with(' ') {
        rest.trim_start().to_string()
    } else {
        collapsed
    }
}

/// Blank every fenced block and inline code span, returning the blanked text
/// and the inline spans that were removed.
///
/// Fences win over inline spans: a lone backtick inside a fenced block is
/// content, not the opening of a span. A fenced block is therefore consumed
/// **whole** the moment it opens, which is both why the scan never needs to
/// carry "am I inside a fence" state and why the block's body cannot survive
/// into the prose. Blanking only the backtick runs would leave the body
/// standing, and the body is exactly where a link-shaped expression lives:
/// `i32[16](0)` reads as a link to `0`.
fn split_code(raw: &str) -> (String, Vec<(usize, String)>) {
    let b = raw.as_bytes();
    let mut prose: Vec<u8> = b.to_vec();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] != b'`' {
            i += 1;
            continue;
        }
        let run = b[i..].iter().take_while(|&&c| c == b'`').count();
        if run >= 3 && opens_a_line(b, i) {
            let end = fence_end(raw, i, run);
            blank(&mut prose, i, end);
            i = end;
            continue;
        }
        // Inline span: closed by an equal-length run on the same line.
        match find_close(b, i + run, run) {
            Some(c) => {
                let content = raw.get(i + run..c).unwrap_or("").to_string();
                spans.push((i + run, content));
                blank(&mut prose, i, c + run);
                i = c + run;
            }
            None => i += run,
        }
    }
    (String::from_utf8_lossy(&prose).into_owned(), spans)
}

/// Is `at` the first non-blank byte of its line?
///
/// A fence may be indented — up to three spaces at top level, further inside a
/// list item — and an indented fence is still a fence. Demanding column zero
/// leaves its body standing in the prose, which is the single thing blanking
/// exists to prevent: the body is where a link-shaped expression lives.
fn opens_a_line(b: &[u8], at: usize) -> bool {
    b[..at]
        .iter()
        .rev()
        .take_while(|&&c| c != b'\n')
        .all(|&c| c == b' ' || c == b'\t')
}

/// End offset of the fenced block opening at `open_at` with `run` backticks.
///
/// The block closes on the first later line whose first non-space character
/// starts a backtick run at least as long. An unterminated fence swallows the
/// rest of the file, which is the conservative reading — a page with a broken
/// fence renders as one big code block for a human reader too.
fn fence_end(raw: &str, open_at: usize, run: usize) -> usize {
    let after_open = raw[open_at..]
        .find('\n')
        .map_or(raw.len(), |n| open_at + n + 1);
    let mut line_start = after_open;
    while line_start < raw.len() {
        let rest = &raw[line_start..];
        let line_len = rest.find('\n').map_or(rest.len(), |n| n + 1);
        let line = &rest[..line_len];
        let ticks = line.trim_start().chars().take_while(|&c| c == '`').count();
        if ticks >= run {
            return line_start + line_len;
        }
        line_start += line_len;
    }
    raw.len()
}

/// Replace `[from, to)` with spaces, keeping newlines so line numbers survive.
fn blank(buf: &mut [u8], from: usize, to: usize) {
    let end = to.min(buf.len());
    for c in buf.iter_mut().take(end).skip(from) {
        if *c != b'\n' {
            *c = b' ';
        }
    }
}

/// Offset of a closing backtick run of exactly `run` length, on the same line.
fn find_close(b: &[u8], from: usize, run: usize) -> Option<usize> {
    let mut i = from;
    while i < b.len() {
        match b[i] {
            b'\n' => return None,
            b'`' => {
                let here = b[i..].iter().take_while(|&&c| c == b'`').count();
                if here == run {
                    return Some(i);
                }
                i += here;
            }
            _ => i += 1,
        }
    }
    None
}

/// The anchors a page offers, from its ATX headings outside fenced blocks.
///
/// `prose` decides which lines are headings (a `#` inside a fenced block is
/// not one); `raw` supplies the text, because a heading's own inline code is
/// part of its slug.
fn headings(raw: &str, prose: &str) -> Vec<String> {
    raw.lines()
        .zip(prose.lines())
        .filter(|(_, p)| p.trim_start().starts_with('#'))
        .map(|(r, _)| slug(r.trim_start().trim_start_matches('#').trim()))
        .collect()
}

/// GitHub's heading slug: lowercase, punctuation dropped, spaces to hyphens.
pub fn slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            c if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            // GitHub keeps an underscore and turns a space into a hyphen; a
            // heading spelled `index_signedness` anchors as `index_signedness`,
            // not `index-signedness`.
            '_' => out.push('_'),
            ' ' | '-' => out.push('-'),
            _ => {}
        }
    }
    out.trim_matches('-').to_string()
}
