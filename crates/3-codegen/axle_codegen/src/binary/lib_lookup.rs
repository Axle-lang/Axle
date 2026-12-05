//! Locate the precompiled Axle staticlibs at link time.
//!
//! The set is the [`ARCHIVES`] table below, the only place it is written down.
//!
//! The search is **relocatable**: no path is baked into the binary, so a
//! release archive unzipped anywhere resolves.

use std::env;
use std::path::{Path, PathBuf};

use axle_common::abi::libraries;

use crate::error::{msg, CodegenError};
use crate::target::TargetSpec;

/// The path of one compiled Axle library, by stem. `target` (not the host)
/// picks the file name, so a cross-compile finds the right suffix;
/// `env_var_full` is the archive's full-path override (e.g. `AXLE_STDLIB`).
///
/// # Search order
/// 1. `env_var_full` (explicit full-path override for this archive alone —
///    the [`ARCHIVES`] row names which one).
/// 2. `{lib_name}` under each of [`search_directories`], in their order.
/// 3. Typed `RuntimeLibNotFound` error.
///
/// The override comes first because it is the only entry a caller names on
/// purpose: behind the relocatable layouts, a dev tree's `target/debug`
/// archives beside `axle.exe` would shadow it silently.
fn find_axle_lib(
    target: &TargetSpec,
    stem: &str,
    env_var_full: &str,
) -> Result<String, CodegenError> {
    let lib_name = lib_file_name(target, stem);

    let mut tried: Vec<String> = Vec::with_capacity(6);

    if let Ok(path) = env::var(env_var_full) {
        if Path::new(&path).exists() {
            return Ok(path);
        }
        tried.push(msg::library_override_missing(env_var_full, path));
    } else {
        tried.push(msg::library_override_unset(env_var_full));
    }

    for directory in search_directories() {
        let candidate = directory.dir.join(&lib_name);
        if candidate.exists() {
            return Ok(candidate.display().to_string());
        }
        tried.push(directory.origin.describe(&candidate));
    }
    if env::var_os(libraries::LIB_DIR_ENV).is_none() {
        tried.push(msg::library_override_unset(libraries::LIB_DIR_ENV));
    }

    let searched = tried
        .iter()
        .map(msg::library_search_step)
        .collect::<Vec<_>>()
        .join("\n");
    Err(CodegenError::RuntimeLibNotFound { lib_name, searched })
}

/// Every archive a binary links, in the order the linker takes them, each with
/// the full-path override that names it on its own.
///
/// One table that the set rule, the whole-directory test and the per-archive
/// search all read, so a new archive is one row.
const ARCHIVES: [(&str, &str); ARCHIVE_COUNT] = [
    (libraries::STDLIB_STEM, libraries::STDLIB_PATH_ENV),
    (libraries::RUNTIME_STEM, libraries::RUNTIME_PATH_ENV),
    (libraries::TLS_STEM, libraries::TLS_PATH_ENV),
    (libraries::REACTOR_STEM, libraries::REACTOR_PATH_ENV),
];

/// How many archives [`ARCHIVES`] names: the width of what
/// [`TargetSpec::runtime_lib_paths`] answers.
pub const ARCHIVE_COUNT: usize = 4;

/// Every archive from the first search directory that holds all of them, in
/// [`TargetSpec::runtime_lib_paths`] order.
///
/// `None` when any full-path override is set: it names one archive on purpose,
/// which a set rule would silently ignore.
fn whole_set_in_one_directory(target: &TargetSpec) -> Option<[String; ARCHIVE_COUNT]> {
    if ARCHIVES.iter().any(|(_, over)| env::var_os(over).is_some()) {
        return None;
    }

    search_directories()
        .iter()
        .map(|directory| &directory.dir)
        .find(|dir| holds_whole_set(target, dir))
        .map(|dir| {
            ARCHIVES.map(|(stem, _)| dir.join(lib_file_name(target, stem)).display().to_string())
        })
}

/// Whether `dir` holds every archive for `target`.
fn holds_whole_set(target: &TargetSpec, dir: &Path) -> bool {
    ARCHIVES
        .iter()
        .all(|(stem, _)| dir.join(lib_file_name(target, stem)).exists())
}

/// One directory an archive is looked for in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SearchDirectory {
    /// The directory itself.
    dir: PathBuf,
    /// Where the directory came from, which is how the diagnostic names it.
    origin: DirectoryOrigin,
}

/// Where a [`SearchDirectory`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectoryOrigin {
    /// One of the layouts around the running executable.
    Relocatable,
    /// The `AXLE_LIB_DIR` directory override.
    LibDirOverride,
}

impl DirectoryOrigin {
    /// How the missing-library diagnostic names `candidate`, a path under a
    /// directory of this origin: the override is named by its variable, so a
    /// user sees which setting pointed the search there.
    fn describe(self, candidate: &Path) -> String {
        match self {
            DirectoryOrigin::Relocatable => candidate.display().to_string(),
            DirectoryOrigin::LibDirOverride => {
                msg::library_candidate_from_override(libraries::LIB_DIR_ENV, candidate.display())
            }
        }
    }
}

/// Every directory an archive is looked for in, in search order, the one
/// list the set rule and the per-archive search both read:
///
/// 1. `<exe_dir>` — standard `rustc` / `clang` layout.
/// 2. `<exe_dir>/lib` — `bin/` + `lib/` split.
/// 3. `<exe_dir>/..` — `cargo test` (test bin in `target/{profile}/deps/`,
///    staticlib in `target/{profile}/`).
/// 4. `<exe_dir>/../lib/axle` — Debian FHS / prefix install: binary at
///    `<prefix>/bin/axle`, libs under `<prefix>/lib/axle/`.
/// 5. `AXLE_LIB_DIR`, when set.
///
/// `current_exe()` can fail on exotic platforms (chroot, `/proc` unreadable);
/// that leaves only the override.
fn search_directories() -> Vec<SearchDirectory> {
    let relocatable = |dir: PathBuf| SearchDirectory {
        dir,
        origin: DirectoryOrigin::Relocatable,
    };
    let mut dirs: Vec<SearchDirectory> = Vec::with_capacity(5);
    if let Ok(exe) = env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            dirs.push(relocatable(exe_dir.to_path_buf()));
            dirs.push(relocatable(exe_dir.join("lib")));
            if let Some(parent) = exe_dir.parent() {
                dirs.push(relocatable(parent.to_path_buf()));
                dirs.push(relocatable(parent.join("lib").join("axle")));
            }
        }
    }
    if let Some(lib_dir) = env::var_os(libraries::LIB_DIR_ENV) {
        dirs.push(SearchDirectory {
            dir: PathBuf::from(lib_dir),
            origin: DirectoryOrigin::LibDirOverride,
        });
    }
    dirs
}

/// The file an archive is called on `target`: `axle_stdlib.lib` on Windows,
/// `libaxle_stdlib.a` elsewhere. Read from the **target**, not the host, so a
/// cross-compile looks for the right one.
fn lib_file_name(target: &TargetSpec, stem: &str) -> String {
    if target.is_windows() {
        format!("{}.lib", stem)
    } else {
        format!("lib{}.a", stem)
    }
}

impl TargetSpec {
    /// The archives every binary is linked against, in `ARCHIVES` order.
    ///
    /// **Resolved as a set.** The first directory holding all of them wins,
    /// which keeps one build from mixing two toolchains: resolved one at a
    /// time, a tree missing the newest archive would take it from
    /// `AXLE_LIB_DIR` and link archives from two builds against each other,
    /// with nothing downstream able to tell.
    ///
    /// When no directory holds the set it falls back to the per-archive search,
    /// which also produces the diagnostic: a full-path override (`AXLE_STDLIB`
    /// and its siblings) is a deliberate mix and is honoured there, and a
    /// missing archive is named by [`CodegenError::RuntimeLibNotFound`] with
    /// every path tried.
    ///
    /// Public so a driver can fold the archives' identity into a build-cache
    /// key: `cargo build -p axle_runtime` rewrites one without relinking
    /// `axle`, so the executable's identity cannot stand in for them.
    pub fn runtime_lib_paths(&self) -> Result<[String; ARCHIVE_COUNT], CodegenError> {
        if let Some(set) = whole_set_in_one_directory(self) {
            return Ok(set);
        }
        let mut found = ARCHIVES.map(|_| String::new());
        for (slot, (stem, over)) in found.iter_mut().zip(ARCHIVES) {
            *slot = find_axle_lib(self, stem, over)?;
        }
        Ok(found)
    }

    /// Fail with a typed `RuntimeLibNotFound` before any LLVM work when an
    /// archive is missing, instead of an `LLVM error: Failed to emit binary`
    /// from a doomed link; called by
    /// [`crate::compiler::Compiler::compile_hir_to_binary`].
    pub(crate) fn verify_runtime_libs_available(&self) -> Result<(), CodegenError> {
        self.runtime_lib_paths().map(|_| ())
    }
}

#[cfg(test)]
#[path = "lib_lookup_tests.rs"]
mod tests;
