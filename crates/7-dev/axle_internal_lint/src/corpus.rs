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
//! guess, and it fails in the expensive direction: a model that stops at the
//! *first* test module hides the production code resuming below it from every
//! rule at once, and refining it into regions is a second guess over the same
//! ground.
//!
//! A parser makes no guess. `#[cfg(test)]` is an attribute on an item, so what
//! it guards is not visited, at any nesting depth, and a production item beside
//! it is visited because it is a sibling. There is nothing to get right and
//! nothing to keep in sync.
//!
//! A file that does not parse is reported rather than skipped: a pass that
//! silently sees nothing is the failure this whole crate exists to remove.

use std::fs;
use std::path::{Path, PathBuf};

use crate::passes;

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

    /// Whether this is a build script, or a module one includes.
    ///
    /// Read by [`Corpus::production`] so the rules about what code *does* skip
    /// it, and by nothing else: the length rule asks about the file.
    pub fn is_build_script(&self) -> bool {
        let s = self.path.to_string_lossy().replace('\\', "/");
        // A build script sits at the crate root — `crates/<layer>/<crate>/build.rs`
        // — and the modules it includes beside it. A `build.rs` under `src` is an
        // ordinary module that happens to share the name, and reading it as a
        // script would hide it from every rule at once.
        let segments: Vec<&str> = s.split('/').collect();
        matches!(segments.as_slice(), ["crates", _, _, "build.rs"]) || s.contains("/build_modules/")
    }

    /// `true` when this file is test code in its own right: an integration
    /// test, a module a `src/tests/` directory holds, a `*_tests.rs` beside the
    /// code it tests, or a file that opens with `#![cfg(test)]`.
    ///
    /// The inner attribute is the one case read from the file and not from its
    /// path: the `mod` line that gates a module sits in another file, so a
    /// module only a test build compiles says so itself or is read as
    /// production.
    pub fn is_test_file(&self) -> bool {
        let s = self.path.to_string_lossy().replace('\\', "/");
        s.contains("/tests/")
            || s.ends_with("/tests.rs")
            || s.rsplit('/')
                .next()
                .is_some_and(|f| f.ends_with("_tests.rs"))
            || passes::is_test_gated(&self.ast.attrs)
    }
}

/// The trees a crate compiles into itself. Everything else under the crate
/// directory — a build script, its helper modules, generated output — runs at
/// build time or is nobody's to fix.
const COMPILED_TREES: [&str; 2] = ["src", "native"];

/// The build scripts, read for the rules whose question is about the file
/// rather than about what the code does.
///
/// A build script runs on the host at build time, which is why the rules about
/// `panic!` and about inline symbol literals are right to skip it: a panic
/// there is a build failure and a string like `"lld_shim.cpp"` is a real file
/// name. None of that is an argument about how long the file is, and the cap
/// applies to a build script as much as to anything else — so they are read,
/// and [`Corpus::production`] is what keeps them out of the other rules.
const BUILD_SCRIPTS: [&str; 1] = ["build.rs"];

/// Every file, parsed. Built once per run.
pub struct Corpus {
    pub files: Vec<SourceFile>,
    /// Files that could not be parsed, with the reason. Never silent: a pass
    /// reading nothing looks exactly like a pass finding nothing.
    pub unparsed: Vec<(PathBuf, String)>,
}

impl SourceFile {
    /// Every source line that is **not** inside a `#[cfg(test)]` item, as
    /// `(1-based line, text)`.
    ///
    /// The reading a text rule needs, taken from the tree. A line scanner has
    /// to guess where test code begins, and the guess fails in the expensive
    /// direction: a model that stops at the *first* test module hides every
    /// production line resuming below it from the rule at once, and a
    /// thousand-line file reads as a hundred.
    ///
    /// Here the span of each test-gated item is exact, at any nesting, and a
    /// production item written beside one is read because it is a sibling.
    pub fn production_lines(&self) -> impl Iterator<Item = (usize, &str)> {
        let excluded = self.test_line_ranges();
        self.text
            .lines()
            .enumerate()
            .map(|(i, l)| (i + 1, l))
            .filter(move |(n, _)| !excluded.iter().any(|(a, b)| n >= a && n <= b))
    }

    /// The inclusive line range of every `#[cfg(test)]` item, outermost only —
    /// a nested one is already inside its parent's.
    fn test_line_ranges(&self) -> Vec<(usize, usize)> {
        use syn::spanned::Spanned;
        self.ast
            .items
            .iter()
            .filter(|i| passes::item_is_test_gated(i))
            .map(|i| {
                let span = i.span();
                (span.start().line, span.end().line)
            })
            .collect()
    }
}

impl Corpus {
    /// Read and parse every workspace crate's Rust under `root`.
    ///
    /// The depth is what selects the crates: the layout is
    /// `crates/<layer>/<crate>`, and a directory at that depth is a crate when
    /// it carries a manifest — the nightly-only fuzz crates in `7-dev` included,
    /// although they are outside the workspace. Within a crate the whole directory is read, so the
    /// `native/` shims are covered like anything else.
    pub fn collect(root: &Path) -> Self {
        let mut files = Vec::new();
        let mut unparsed = Vec::new();
        let crates = root.join("crates");
        for layer in read_dir_sorted(&crates) {
            for krate in read_dir_sorted(&layer) {
                // A workspace crate declares itself with a manifest at this
                // depth; a directory without one is not a crate.
                if !krate.join("Cargo.toml").is_file() {
                    continue;
                }
                for tree in COMPILED_TREES {
                    let dir = krate.join(tree);
                    if dir.is_dir() {
                        collect_rs(&dir, root, &mut files, &mut unparsed);
                    }
                }
                for script in BUILD_SCRIPTS {
                    let path = krate.join(script);
                    if path.is_file() {
                        read_one(&path, root, &mut files, &mut unparsed);
                    }
                }
                // The modules a build script includes sit beside it rather than
                // under `src`, and they are the bulk of one.
                let modules = krate.join("build_modules");
                if modules.is_dir() {
                    collect_rs(&modules, root, &mut files, &mut unparsed);
                }
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Self { files, unparsed }
    }

    /// Every production file — test files and build scripts excluded whole.
    pub fn production(&self) -> impl Iterator<Item = &SourceFile> {
        self.files
            .iter()
            .filter(|f| !f.is_test_file() && !f.is_build_script())
    }

    /// The same, with the build scripts. For a rule whose question is about the
    /// file — its length — rather than about what the code does.
    pub fn production_and_build_scripts(&self) -> impl Iterator<Item = &SourceFile> {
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
        read_one(&path, root, files, unparsed);
    }
}

/// Read and parse one source into the corpus.
fn read_one(
    path: &Path,
    root: &Path,
    files: &mut Vec<SourceFile>,
    unparsed: &mut Vec<(PathBuf, String)>,
) {
    let rel = path.strip_prefix(root).unwrap_or(path).to_path_buf();
    let Ok(text) = fs::read_to_string(path) else {
        unparsed.push((rel, "not readable as UTF-8".to_string()));
        return;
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
