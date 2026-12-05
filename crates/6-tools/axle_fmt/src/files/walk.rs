//! Source discovery for a directory argument.
//!
//! A formatter that rewrites every `.axle` file under a directory must not
//! follow a symbolic link back into the tree it is walking, and must not
//! recurse without bound. Symbolic links are never followed (the file they
//! point at is formatted where it really lives), each directory is visited at
//! most once by canonical path, and depth is capped.
//!
//! Entry: a directory. Exit: its `.axle` files in a deterministic order.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The extension of an Axle source file.
const AXLE_EXTENSION: &str = "axle";
/// Deepest directory nesting the walk descends into.
const MAX_WALK_DEPTH: usize = 64;

/// Every `.axle` file under `root`, sorted by path.
///
/// # Errors
///
/// The I/O error of the first directory that cannot be read, or of the
/// first one nested deeper than the walk's cap: a tree the walk cannot cover
/// must not be reported clean.
pub fn collect_axle_files(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut pending: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = pending.pop() {
        if depth > MAX_WALK_DEPTH {
            return Err(io::Error::other(format!(
                "directory `{}` is nested deeper than {MAX_WALK_DEPTH} levels",
                dir.display()
            )));
        }
        if !visited.insert(fs::canonicalize(&dir)?) {
            continue;
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            match (kind.is_symlink(), kind.is_dir(), kind.is_file()) {
                (true, _, _) => {}
                (false, true, _) => pending.push((path, depth + 1)),
                (false, false, true) if path.extension().is_some_and(|e| e == AXLE_EXTENSION) => {
                    files.push(path)
                }
                (false, false, _) => {}
            }
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("axle_fmt_walk_{}_{}", process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn test_collect_axle_files_finds_nested_sources_only() {
        let root = scratch("nested");
        fs::create_dir_all(root.join("a").join("b")).expect("nested dirs");
        fs::write(root.join("top.axle"), "").expect("write");
        fs::write(root.join("a").join("b").join("deep.axle"), "").expect("write");
        fs::write(root.join("a").join("notes.md"), "").expect("write");
        let found = collect_axle_files(&root).expect("walk");
        assert_eq!(
            found,
            vec![
                root.join("a").join("b").join("deep.axle"),
                root.join("top.axle")
            ]
        );
    }

    #[test]
    fn test_collect_axle_files_missing_root_is_an_error() {
        assert!(collect_axle_files(&scratch("missing").join("absent")).is_err());
    }

    #[test]
    fn test_collect_axle_files_refuses_a_directory_deeper_than_the_cap() {
        let root = scratch("deep");
        let mut deep = root.clone();
        for _ in 0..=MAX_WALK_DEPTH {
            deep.push("d");
        }
        deep.push("d");
        fs::create_dir_all(&deep).expect("deep dirs");
        fs::write(deep.join("m.axle"), "").expect("write");
        let err = collect_axle_files(&root).expect_err("an over-deep tree is an error");
        assert!(err.to_string().contains("nested deeper"));
    }

    #[cfg(unix)]
    #[test]
    fn test_collect_axle_files_does_not_follow_a_symlink_loop() {
        let root = scratch("loop");
        fs::create_dir_all(root.join("sub")).expect("dir");
        fs::write(root.join("sub").join("m.axle"), "").expect("write");
        std::os::unix::fs::symlink(&root, root.join("sub").join("back")).expect("symlink");
        let found = collect_axle_files(&root).expect("the walk terminates");
        assert_eq!(found, vec![root.join("sub").join("m.axle")]);
    }
}
