//! What the stdlib probes share: the set of `.axle` sources they run over.

use std::fs;
use std::path::{Path, PathBuf};

/// The stdlib's `axle/` root and every `.axle` file below it, in path order.
///
/// The tree is grouped by module folder, so the walk recurses — a flat
/// `read_dir` over `axle/` yields directories only, and a probe would report a
/// clean run over an empty set.
pub fn stdlib_axle_files() -> (PathBuf, Vec<PathBuf>) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("axle");
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    (root, files)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("axle/ readdir") {
        let entry = entry.expect("readdir");
        let path = entry.path();
        if entry.file_type().expect("file_type").is_dir() {
            walk(&path, out);
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) == Some("axle") {
            out.push(path);
        }
    }
}
