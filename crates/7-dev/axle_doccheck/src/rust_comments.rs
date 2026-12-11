//! Rust comments, read as documentation.
//!
//! A `//!` or `///` block cites the same things a `docs/internal` page cites: a
//! repository path, a `file.rs:120` line, an `E0xxx`, a `CONV-XXX`, a
//! `check_*.sh`, a variant of a closed enum. Those citations rot for exactly the
//! same reason — a file is split, a gate is retired, a variant is renamed — and
//! a comment that names something gone sends its reader to a wrong conclusion
//! held with confidence, which is the failure this crate exists to end.
//!
//! # One rule: everything that is not a comment is blanked
//!
//! A `.rs` file becomes a [`Page`] whose non-comment bytes are spaces of the
//! same length. Every check then runs unchanged, and three properties come out
//! of the shape rather than out of special cases:
//!
//! * **A string literal is not a citation.** `axle_doccheck`'s own fixtures
//!   write `"Enforced by \`check_imaginary.sh\`."` as *test data* — a gate
//!   that named nothing would be reported, correctly, if the scan read the
//!   file's characters. Blanked, it is not there.
//! * **Line numbers stay exact**, because blanking preserves every offset.
//! * **The markdown treatment still applies.** A comment's fenced block and
//!   its inline spans are split by the same [`corpus::split_code`] the pages
//!   go through, so a doc example naming a path is prose and a backticked
//!   path is a claim.
//!
//! # What is deliberately not read
//!
//! A rustdoc **intra-doc link** is blanked with everything else that is not
//! prose. `cargo doc` resolves those and warns on a broken one, so checking
//! them here would be a second authority free to disagree with the compiler
//! about the same claim.
//!
//! What tells one from a documentation link is the **target**, not the
//! brackets: rustdoc writes both ``[`Self::seal`]`` and
//! ``[`raw`](Self::raw)``, and the second is `[text](target)` exactly like a
//! markdown link. A reference to this repository is a *path* — it carries a
//! separator or an extension — and `Self::raw`, `crate::ports` and
//! `axle_hir::program::HirProgram` carry neither. Interval notation like `[0, n)` and a
//! bracketed aside go the same way, for the same reason: nothing follows
//! them.

use std::fs;
use std::path::{Path, PathBuf};

use crate::corpus::{self, Page};

/// Every `.rs` under `root`, as pages whose only content is their comments.
///
/// Sorted, so a report is reproducible. A file with no comment at all still
/// becomes a page: it contributes no reference, costs one blank string, and
/// keeps the scanned count honest about what was read.
pub fn load_tree(repo: &Path, root: &Path) -> Vec<Page> {
    let mut files = Vec::new();
    collect_rs(root, &mut files);
    files.sort();
    files.iter().filter_map(|p| load(repo, p)).collect()
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            // Build output is generated: nobody can fix a citation in it, and
            // reading it would make the scanned count a property of how
            // recently somebody built.
            if p.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            collect_rs(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

fn load(repo: &Path, path: &Path) -> Option<Page> {
    let raw = fs::read_to_string(path).ok()?;
    let mut comments = blank_all_but_comments(&raw);
    blank_intra_doc_links(&mut comments);
    Some(corpus::page_from_text(repo, path, raw, comments))
}

/// Blank every `[…]` that no `(` follows.
///
/// That shape is a rustdoc intra-doc link, and it is `cargo doc`'s to resolve.
/// It is also interval notation — `[0, n)` — and a bracketed aside. None of
/// the three is a link a reader follows, and all three read as one to a
/// markdown scanner.
fn blank_intra_doc_links(content: &mut String) {
    let b = content.clone().into_bytes();
    let mut out = b.clone();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] != b'[' {
            i += 1;
            continue;
        }
        let Some(close) = b[i..].iter().position(|&c| c == b']').map(|p| i + p) else {
            break;
        };
        // The span reaches the closing paren when one opens right after, so
        // the whole construct is blanked rather than leaving a dangling target.
        let mut end = close;
        let mut target_is_a_path = false;
        if b.get(close + 1) == Some(&b'(') {
            if let Some(rp) = b[close + 2..].iter().position(|&c| c == b')') {
                let stop = close + 2 + rp;
                let target = String::from_utf8_lossy(&b[close + 2..stop]).into_owned();
                target_is_a_path = looks_like_a_path(&target);
                end = stop;
            }
        }
        if !target_is_a_path {
            for k in i..=end.min(b.len().saturating_sub(1)) {
                if b[k] != b'\n' {
                    out[k] = b' ';
                }
            }
        }
        i = end + 1;
    }
    *content = String::from_utf8_lossy(&out).into_owned();
}

/// `true` when a link target addresses the repository rather than a Rust item.
///
/// A path carries a separator or an extension. `Self::raw`, `crate::ports` and
/// `axle_hir::program::HirProgram` carry neither, and an anchor-only `#section` refers
/// within the page it is written on.
fn looks_like_a_path(target: &str) -> bool {
    let t = target.trim();
    if t.is_empty() || t.starts_with('#') {
        return false;
    }
    t.contains('/')
        || t.rsplit_once('.').is_some_and(|(_, ext)| {
            !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
}

/// Replace every byte outside a comment with a space, keeping the length.
///
/// The scan is a small state machine over the four things that can hold a `//`
/// and not open a comment: a string literal, a raw string, a char literal, and
/// a block comment. Getting any of them wrong shows up as a false finding on
/// text nobody wrote as documentation, which is the direction that gets a
/// checker switched off.
fn blank_all_but_comments(raw: &str) -> String {
    let b = raw.as_bytes();
    let mut out: Vec<u8> = b
        .iter()
        .map(|&c| if c == b'\n' { b'\n' } else { b' ' })
        .collect();
    let mut i = 0usize;

    while i < b.len() {
        match b[i] {
            // A line comment runs to the end of the line, and its marker is
            // blanked with it: `///` is not part of the prose a check reads.
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let start = i;
                let end = line_end(b, i);
                let marker = marker_len(b, start);
                let body = (start + marker)..end;
                out[body.clone()].copy_from_slice(&b[body]);
                i = end;
            }
            // A block comment. Its body is documentation when it opens `/**`,
            // and commented-out code otherwise; both are read, because a
            // citation inside either is a citation a reader follows.
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = block_end(b, i + 2);
                for k in (i + 2)..end.min(b.len()) {
                    if b[k] != b'\n' {
                        out[k] = b[k];
                    }
                }
                i = end;
            }
            b'"' => i = string_end(b, i + 1),
            b'r' if raw_string_hashes(b, i).is_some() => {
                let hashes = raw_string_hashes(b, i).unwrap_or(0);
                i = raw_string_end(b, i + 1 + hashes + 1, hashes);
            }
            b'\'' => i = char_end(b, i + 1),
            _ => i += 1,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// How many bytes the line-comment marker takes — `//`, `///` or `//!`.
fn marker_len(b: &[u8], at: usize) -> usize {
    match b.get(at + 2) {
        Some(b'/') | Some(b'!') => 3,
        _ => 2,
    }
}

fn line_end(b: &[u8], from: usize) -> usize {
    b[from..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |p| from + p)
}

/// The end of a `/* … */`, counting nested opens the way Rust does.
fn block_end(b: &[u8], mut i: usize) -> usize {
    let mut depth = 1usize;
    while i < b.len() {
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            depth += 1;
            i += 2;
        } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    b.len()
}

fn string_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

/// The hash count of a raw string opening at `at`, if one opens there.
fn raw_string_hashes(b: &[u8], at: usize) -> Option<usize> {
    if b.get(at) != Some(&b'r') {
        return None;
    }
    let hashes = b[at + 1..].iter().take_while(|&&c| c == b'#').count();
    (b.get(at + 1 + hashes) == Some(&b'"')).then_some(hashes)
}

fn raw_string_end(b: &[u8], mut i: usize, hashes: usize) -> usize {
    while i < b.len() {
        if b[i] == b'"' && b[i + 1..].iter().take(hashes).all(|&c| c == b'#') {
            return i + 1 + hashes;
        }
        i += 1;
    }
    b.len()
}

/// The end of a char literal — or of the lifetime that shares its opening
/// quote, which is the reason this cannot simply scan to the next `'`.
fn char_end(b: &[u8], i: usize) -> usize {
    // `'a` and `'static`: a quote followed by an identifier and no closing
    // quote is a lifetime, and consuming to the next quote in the file would
    // swallow whatever sits between.
    match b.get(i) {
        Some(b'\\') => b[i..]
            .iter()
            .position(|&c| c == b'\'')
            .map_or(b.len(), |p| i + p + 1),
        Some(_) if b.get(i + 1) == Some(&b'\'') => i + 2,
        _ => i,
    }
}
