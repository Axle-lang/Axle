//! `textDocument/documentLink`.
//!
//! Turns each segment of the module path in a `use crate::… ;` /
//! `use <sibling>::… ;` line into a click-through link: the segment's module
//! file, or the folder of the modules below it. `use`
//! declarations are dropped during lowering, so the paths are recovered
//! from the rope (sharing `imports`' `USE_PREFIX` / `PATH_SEP`) and
//! resolved with the same `axle_project` rules the compiler uses.
//! `std::…` imports have no on-disk target in a user project and are
//! skipped.

use std::path::{Path, PathBuf};

use tower_lsp::lsp_types::{DocumentLink, Position, Range, Url};

use axle_project::graph::canon;
use axle_project::model::ProjectModel;
use axle_project::module_dir_for;

use crate::session::conversions;
use crate::session::document::Document;
use crate::session::imports;

/// Resolve every importable `use`-path in `doc`: one link per module segment.
pub fn links(doc: &Document) -> Vec<DocumentLink> {
    let Some(path) = doc.path.as_ref() else {
        return Vec::new();
    };
    let model = axle_project::model::discover(path);
    let dir = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut out = Vec::new();
    for (line_idx, text) in conversions::lsp_line_texts(&doc.rope).enumerate() {
        out.extend(links_for_line(&text, line_idx as u32, &dir, &model));
    }
    out
}

/// The links of one source line if it is a `use` of a project module: each
/// segment of the module path links to what the path up to it names — the
/// module file, or the folder holding the modules below it — so a click lands
/// one level at a time instead of always on the last file. The imported leaf
/// (a symbol, not a module) gets none.
fn links_for_line(line: &str, line_no: u32, dir: &Path, model: &ProjectModel) -> Vec<DocumentLink> {
    let trimmed_start = line.len() - line.trim_start().len();
    let Some(after_use) = line.trim_start().strip_prefix(imports::USE_PREFIX) else {
        return Vec::new();
    };
    let path_start = trimmed_start + imports::USE_PREFIX.len();

    // The module path is everything up to the first `{` (grouped import),
    // `;`, or whitespace — and never includes the trailing symbol's braces.
    let path_end_rel = after_use
        .find(['{', ';', ' ', '\t', '\r', '\n'])
        .unwrap_or(after_use.len());
    let path_text = &after_use[..path_end_rel];
    let segs: Vec<&str> = path_text.split(imports::PATH_SEP).collect();

    let mut out = Vec::new();
    let mut column = path_start;
    for (index, seg) in segs.iter().enumerate() {
        let start = column;
        column += seg.len() + imports::PATH_SEP.len();
        if seg.is_empty() {
            continue;
        }
        let Some((target, tooltip)) = module_target(dir, model, &segs[..=index]) else {
            break;
        };
        let Ok(uri) = Url::from_file_path(target) else {
            break;
        };
        out.push(DocumentLink {
            range: Range::new(
                Position::new(line_no, start as u32),
                Position::new(line_no, (start + seg.len()) as u32),
            ),
            target: Some(uri),
            tooltip: Some(tooltip.into()),
            data: None,
        });
    }
    out
}

/// What the path `segs` names on disk: its module file, else the folder of
/// the modules below it. `None` for `std::…`, for an imported symbol, and for
/// an unresolved path.
fn module_target(
    dir: &Path,
    model: &ProjectModel,
    segs: &[&str],
) -> Option<(PathBuf, &'static str)> {
    let base = module_dir_for(dir, &model.root, segs)?;
    let file = base.with_extension("axle");
    if canon(&file).is_file() {
        return Some((file, "Go to module"));
    }
    canon(&base).is_dir().then_some((base, "Show folder"))
}

/// The `.axle` file of the module named by `segments`, relative to the
/// importing file `from`, using the project rules the compiler uses.
pub(crate) fn module_file_of(from: &Path, segments: &[String]) -> Option<PathBuf> {
    let model = axle_project::model::discover(from);
    let dir = from.parent().unwrap_or_else(|| Path::new("."));
    let refs: Vec<&str> = segments.iter().map(String::as_str).collect();
    let base = module_dir_for(dir, &model.root, &refs)?;
    let file = base.with_extension("axle");
    canon(&file).is_file().then_some(file)
}
