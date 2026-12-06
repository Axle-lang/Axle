//! Reading the native crate's Rust tree into the graph's sources.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::graph::Fallibility;

/// Parse the whole native crate tree once and resolve every function's exception
/// classes over it.
///
/// The crate, not the file, is the unit: a shim that raises through a helper
/// in a sibling module (`refusal::raise`) is fallible too, and a per-file scan
/// would mark only the shims whose helper happens to sit beside them. A file
/// that does not parse is reported: a helper it held leaves the class set it
/// would have contributed incomplete, and silence would read as "nothing
/// raises there".
pub(crate) fn load_fallibility(native_dir: &Path) -> (Fallibility, Vec<String>) {
    let mut paths = Vec::new();
    let mut issues = Vec::new();
    collect_rust_files(native_dir, &mut paths, &mut issues);
    let mut parsed: Vec<(Vec<String>, syn::File)> = Vec::new();
    for path in paths {
        let parsed_file = fs::read_to_string(&path).and_then(|text| {
            syn::parse_file(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        });
        match parsed_file {
            Ok(file) => parsed.push((module_path(native_dir, &path), file)),
            Err(e) => issues.push(format!("scanning {}: {}", path.display(), e)),
        }
    }
    (Fallibility::of(&parsed), issues)
}

fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>, issues: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        issues.push(format!("scanning {}: unreadable directory", dir.display()));
        return;
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                issues.push(format!("scanning an entry of {}: {}", dir.display(), e));
                continue;
            }
        };
        let path = entry.path();
        if path.is_dir() {
            collect_rust_files(&path, out, issues);
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// The module components a file occupies under the native crate: its directory chain
/// plus its stem, with a `mod.rs` contributing its directory alone.
fn module_path(root: &Path, path: &Path) -> Vec<String> {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let mut segments: Vec<String> = relative
        .parent()
        .into_iter()
        .flat_map(|parent| parent.components())
        .filter_map(|component| component.as_os_str().to_str().map(str::to_string))
        .collect();
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        if stem != "mod" {
            segments.push(stem.to_string());
        }
    }
    segments
}
