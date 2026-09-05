//! The one walk and the one parse every pass rides.
//!
//! Entry: a repository root. Exit: every `.rs` under each workspace crate read
//! once, parsed once, and handed to every pass. The shell suite this replaces
//! did the opposite — thirty-three scripts, each walking the same seventeen
//! hundred files with its own `grep`.
//!
//! **What the crate compiles into itself**, which is `src/` *and* `native/`.
//! The `native/` trees hold the FFI shims — production Rust that ships in
//! every compiled program — and they sit beside `src/`, not inside it. A walk
//! keyed on `src/` reads none of them, which would have quietly narrowed every
//! rule that moved here from a gate walking `crates` flat.
//!
//! A **build script** is not in it, and that is a decision rather than an
//! omission. `build.rs` and the modules it includes run on the host at build
//! time: a `panic!` there is a build failure and not a crash, exactly as in a
//! `const` initialiser, and a string like `"lld_shim.cpp"` is a real file name
//! rather than a label somebody should have named once. Reading them reported
//! all three.
//!
//! # Production code is a shape here, not a line range
//!
//! Every gate has to exclude inline test code, and in a line scanner that is a
//! guess: find the `#[cfg(test)]` marker and take the lines after it. The
//! guess has already been wrong in this repository in the expensive direction
//! — a model that stopped at the *first* test module hid production code that
//! resumed below it from every gate at once, and the fix was a second guess
//! about regions.
//!
//! A parser has no such problem. `#[cfg(test)]` is an attribute on an item, so
//! [`SourceFile::items`] simply does not yield what it guards, at any nesting
//! depth, and a production item after one is yielded because it is a sibling.
//! There is nothing to get right and nothing to keep in sync.
//!
//! A file that does not parse is reported rather than skipped: a pass that
//! silently sees nothing is the failure this whole crate exists to remove.

use std::fs;
use std::path::{Path, PathBuf};

/// One parsed Rust source file.
pub struct SourceFile {
    /// Repository-relative, so a finding reads the same on every machine.
    pub path: PathBuf,
    /// The text, kept for the passes that must answer a question the syntax
    /// tree does not carry — a comment's wording, a file's length.
    pub text: String,
    /// The syntax tree, with `#[cfg(test)]` items still in place: filtering
    /// happens at the walk ([`SourceFile::production_items`]) so a pass that
    /// genuinely wants to inspect test code can.
    pub ast: syn::File,
}

impl SourceFile {
    /// The crate directory this file belongs to, as `crates/<layer>/<crate>`.
    pub fn crate_dir(&self) -> Option<PathBuf> {
        let mut parts = self.path.components();
        let a = parts.next()?;
        let b = parts.next()?;
        let c = parts.next()?;
        Some(Path::new(&a).join(b).join(c))
    }

    /// The crate's name — the third path component.
    pub fn crate_name(&self) -> Option<&str> {
        self.path.components().nth(2)?.as_os_str().to_str()
    }

    /// `true` when this file is test code in its own right: an integration
    /// test, or a module a `src/tests/` directory holds.
    pub fn is_test_file(&self) -> bool {
        let s = self.path.to_string_lossy().replace('\\', "/");
        s.contains("/tests/")
            || s.ends_with("/tests.rs")
            || s.rsplit('/')
                .next()
                .is_some_and(|f| f.ends_with("_tests.rs"))
    }
}

/// The trees a crate compiles into itself. Everything else under the crate
/// directory — a build script, its helper modules, generated output — runs at
/// build time or is nobody's to fix.
const COMPILED_TREES: [&str; 2] = ["src", "native"];

/// Every file, parsed. Built once per run.
pub struct Corpus {
    pub files: Vec<SourceFile>,
    /// Files that could not be parsed, with the reason. Never silent: a pass
    /// reading nothing looks exactly like a pass finding nothing.
    pub unparsed: Vec<(PathBuf, String)>,
}

impl Corpus {
    /// Read and parse every workspace crate's Rust under `root`.
    ///
    /// The depth is what selects the crates: the layout is
    /// `crates/<layer>/<crate>`, and `crates/axle_fuzz` sits one level up
    /// because it is outside the workspace — excluded by the same rule that
    /// includes the rest. Within a crate the whole directory is read, so the
    /// `native/` shims are covered like anything else.
    pub fn collect(root: &Path) -> Self {
        let mut files = Vec::new();
        let mut unparsed = Vec::new();
        let crates = root.join("crates");
        for layer in read_dir_sorted(&crates) {
            for krate in read_dir_sorted(&layer) {
                // A workspace crate declares itself with a manifest at this
                // depth. `crates/axle_fuzz` carries one a level up because it
                // is outside the workspace, and is excluded by the same rule
                // that includes the rest.
                if !krate.join("Cargo.toml").is_file() {
                    continue;
                }
                for tree in COMPILED_TREES {
                    let dir = krate.join(tree);
                    if dir.is_dir() {
                        collect_rs(&dir, root, &mut files, &mut unparsed);
                    }
                }
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Self { files, unparsed }
    }

    /// Every production file — test files excluded whole.
    pub fn production(&self) -> impl Iterator<Item = &SourceFile> {
        self.files.iter().filter(|f| !f.is_test_file())
    }
}

fn read_dir_sorted(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

fn collect_rs(
    dir: &Path,
    root: &Path,
    files: &mut Vec<SourceFile>,
    unparsed: &mut Vec<(PathBuf, String)>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_rs(&path, root, files, unparsed);
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        let Ok(text) = fs::read_to_string(&path) else {
            unparsed.push((rel, "not readable as UTF-8".to_string()));
            continue;
        };
        match syn::parse_file(&text) {
            Ok(ast) => files.push(SourceFile {
                path: rel,
                text,
                ast,
            }),
            Err(e) => unparsed.push((rel, e.to_string())),
        }
    }
}
