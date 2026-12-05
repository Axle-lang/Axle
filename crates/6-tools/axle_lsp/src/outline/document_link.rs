//! `textDocument/documentLink`.
//!
//! Turns the module path in each `use crate::… ;` / `use <sibling>::… ;`
//! line into a click-through link to the target `.axle` file. `use`
//! declarations are dropped during lowering, so the paths are recovered
//! from the rope (sharing `imports`' `USE_PREFIX` / `PATH_SEP`) and
//! resolved with the same `axle_project` rules the compiler uses.
//! `std::…` imports have no on-disk target in a user project and are
//! skipped.

use std::path::{Path, PathBuf};

use tower_lsp::lsp_types::{DocumentLink, Position, Range, Url};

use axle_project::{canon, module_dir_for, ProjectModel};

use crate::session::conversions;
use crate::session::document::Document;
use crate::session::imports;

/// Resolve every importable `use`-path in `doc` to its module file.
pub fn links(doc: &Document) -> Vec<DocumentLink> {
    let Some(path) = doc.path.as_ref() else {
        return Vec::new();
    };
    let model = axle_project::discover(path);
    let dir = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut out = Vec::new();
    for (line_idx, text) in conversions::lsp_line_texts(&doc.rope).enumerate() {
        if let Some(link) = link_for_line(&text, line_idx as u32, &dir, &model) {
            out.push(link);
        }
    }
    out
}

/// Build a link for one source line if it is a `use` of a resolvable
/// project module. The link covers the module-path portion of the line.
fn link_for_line(
    line: &str,
    line_no: u32,
    dir: &Path,
    model: &ProjectModel,
) -> Option<DocumentLink> {
    let trimmed_start = line.len() - line.trim_start().len();
    let after_use = line.trim_start().strip_prefix(imports::USE_PREFIX)?;
    let path_start = trimmed_start + imports::USE_PREFIX.len();

    // The module path is everything up to the first `{` (grouped import),
    // `;`, or whitespace — and never includes the trailing symbol's
    // braces. The leaf may be a symbol or the module itself.
    let path_end_rel = after_use
        .find(['{', ';', ' ', '\t', '\r', '\n'])
        .unwrap_or(after_use.len());
    let path_text = &after_use[..path_end_rel];
    if path_text.is_empty() {
        return None;
    }
    let segs: Vec<&str> = path_text.split(imports::PATH_SEP).collect();

    let (target, covered_segs) = resolve_module_file(dir, model, &segs)?;
    let target_uri = Url::from_file_path(target).ok()?;

    // Cover from the path start to the end of the segments that form the
    // module (dropping a trailing symbol leaf when the module is shorter).
    let covered_len: usize = covered_segs.iter().map(|s| s.len()).sum::<usize>()
        + imports::PATH_SEP.len() * covered_segs.len().saturating_sub(1);
    let start_col = path_start as u32;
    let end_col = (path_start + covered_len.min(path_text.len())) as u32;

    Some(DocumentLink {
        range: Range::new(
            Position::new(line_no, start_col),
            Position::new(line_no, end_col),
        ),
        target: Some(target_uri),
        tooltip: Some("Go to module".into()),
        data: None,
    })
}

/// Resolve `segs` to an existing module `.axle` file, returning the file
/// and the segment slice that forms the module. Tries the full path first
/// (a module import), then drops the trailing symbol leaf (a symbol
/// import). `std::…` and unresolved paths yield `None`.
fn resolve_module_file<'a>(
    dir: &Path,
    model: &ProjectModel,
    segs: &'a [&'a str],
) -> Option<(PathBuf, &'a [&'a str])> {
    for take in [segs.len(), segs.len().saturating_sub(1)] {
        if take == 0 {
            continue;
        }
        let candidate_segs = &segs[..take];
        let Some(base) = module_dir_for(dir, &model.root, candidate_segs) else {
            return None; // `std::…` — module_dir_for already rejected it.
        };
        let file = base.with_extension("axle");
        if canon(&file).is_file() {
            return Some((file, candidate_segs));
        }
    }
    None
}
