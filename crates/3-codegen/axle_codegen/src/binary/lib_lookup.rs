//! Locate the precompiled Axle staticlibs at link time.
//!
//! The set is the `ARCHIVES` table below, and that table is the only place
//! it is written down: naming the members again in prose is how a page comes
//! to claim a set the code stopped holding.
//!
//! Search is **relocatable**: nothing baked into the binary at build
//! time, so unzipping a release archive anywhere on disk Just Works.

use std::env;
use std::path::{Path, PathBuf};

use axle_common::abi::libraries;

use crate::error::CodegenError;
use crate::target::TargetSpec;

/// Search for a compiled Axle library by stem name.
///
/// # Arguments
/// * `target` — picks `.lib` on Windows, `lib{stem}.a` elsewhere, so
///   cross-compiling from Linux to Windows picks the right suffix.
/// * `stem` — library stem (e.g., `"axle_stdlib"`).
/// * `env_var_full` — full-path env var override (e.g., `"AXLE_STDLIB"`).
///
/// # Search order
/// 1. `env_var_full` (explicit full-path override for this archive alone —
///    the `ARCHIVES` row names which one).
/// 2. `<exe_dir>/{lib_name}` — standard `rustc` / `clang` layout.
/// 3. `<exe_dir>/lib/{lib_name}` — `bin/` + `lib/` split.
/// 4. `<exe_dir>/../{lib_name}` — `cargo test` (test bin in
///    `target/{profile}/deps/`, staticlib in `target/{profile}/`).
/// 5. `<exe_dir>/../lib/axle/{lib_name}` — Debian FHS / prefix
///    install: binary at `<prefix>/bin/axle`, libs under
///    `<prefix>/lib/axle/`.
/// 6. `AXLE_LIB_DIR` env (directory override).
/// 7. Typed `RuntimeLibNotFound` error.
///
/// The override comes first because it is the only entry a caller names on
/// purpose: behind the relocatable layouts, a dev tree's `target/debug`
/// archives beside `axle.exe` would shadow it and link them without a word.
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
        tried.push(format!("{} env: {}", env_var_full, path));
    } else {
        tried.push(format!("{} env (unset)", env_var_full));
    }

    // (2)–(5): relocatable lookup around the running exe.
    // `current_exe()` can fail on exotic platforms (chroot, /proc
    // unreadable) — treat that as "no relocatable lookup possible".
    if let Ok(exe) = env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            let parent = exe_dir.parent();
            let candidates = [
                exe_dir.join(&lib_name),
                exe_dir.join("lib").join(&lib_name),
                parent.map(|p| p.join(&lib_name)).unwrap_or_default(),
                parent
                    .map(|p| p.join("lib").join("axle").join(&lib_name))
                    .unwrap_or_default(),
            ];
            for c in candidates {
                if c.as_os_str().is_empty() {
                    continue;
                }
                if c.exists() {
                    return Ok(c.display().to_string());
                }
                tried.push(c.display().to_string());
            }
        }
    }

    if let Ok(lib_dir) = env::var(libraries::LIB_DIR_ENV) {
        let lib_path = Path::new(&lib_dir).join(&lib_name);
        if lib_path.exists() {
            return Ok(lib_path.display().to_string());
        }
        tried.push(format!(
            "{}: {}",
            libraries::LIB_DIR_ENV,
            lib_path.display()
        ));
    } else {
        tried.push(format!("{} env (unset)", libraries::LIB_DIR_ENV));
    }

    let searched = tried
        .iter()
        .map(|p| format!("  - {}", p))
        .collect::<Vec<_>>()
        .join("\n");
    Err(CodegenError::RuntimeLibNotFound { lib_name, searched })
}

/// Every archive a binary links, in the order the linker takes them, each with
/// the full-path override that names it on its own.
///
/// One table rather than a list repeated per rule: the set rule, the
/// whole-directory test and the per-archive search all read it, so a fifth
/// archive is one row here and not three edits that can disagree.
const ARCHIVES: [(&str, &str); ARCHIVE_COUNT] = [
    (libraries::STDLIB_STEM, libraries::STDLIB_PATH_ENV),
    (libraries::RUNTIME_STEM, libraries::RUNTIME_PATH_ENV),
    (libraries::TLS_STEM, libraries::TLS_PATH_ENV),
    (libraries::REACTOR_STEM, libraries::REACTOR_PATH_ENV),
];

/// How many archives [`ARCHIVES`] names — the width of what
/// [`runtime_lib_paths`] answers.
pub const ARCHIVE_COUNT: usize = 4;

/// The archives every binary is linked against, in `ARCHIVES` order.
///
/// **Resolved as a set.** The first directory holding all of them wins, which
/// is what keeps one build from mixing two toolchains: resolved one at a time,
/// a tree that predates the newest archive — any dev or install tree built
/// before it was added — has the rest beside the executable and takes that one
/// from `AXLE_LIB_DIR`, linking archives from two different builds against
/// each other. Nothing downstream can tell.
///
/// Only when no directory holds the set does it fall back to the per-archive
/// search, which is also what produces the diagnostic: a full-path override
/// (`AXLE_STDLIB` and its siblings) is a deliberate mix and is honoured
/// there, and a genuinely missing archive is named by
/// [`CodegenError::RuntimeLibNotFound`] with every path it tried.
///
/// Public so a driver can fold the archives' identity into a build-cache key:
/// `cargo build -p axle_runtime` rewrites one without relinking `axle`, so
/// the executable's own identity cannot stand in for them, and a key that
/// left them out would serve a binary linked against the previous archive.
pub fn runtime_lib_paths(target: &TargetSpec) -> Result<[String; ARCHIVE_COUNT], CodegenError> {
    if let Some(set) = whole_set_in_one_directory(target) {
        return Ok(set);
    }
    let mut found = ARCHIVES.map(|_| String::new());
    for (slot, (stem, over)) in found.iter_mut().zip(ARCHIVES) {
        *slot = find_axle_lib(target, stem, over)?;
    }
    Ok(found)
}

/// Every archive from the first search directory that holds all of them, in
/// the order [`runtime_lib_paths`] answers.
///
/// Skipped entirely when any full-path override is set: that names one archive
/// on purpose, and a set rule would silently ignore it.
fn whole_set_in_one_directory(target: &TargetSpec) -> Option<[String; ARCHIVE_COUNT]> {
    if ARCHIVES.iter().any(|(_, over)| env::var_os(over).is_some()) {
        return None;
    }

    search_directories()
        .iter()
        .find(|dir| holds_whole_set(target, dir))
        .map(|dir| {
            ARCHIVES.map(|(stem, _)| dir.join(lib_file_name(target, stem)).display().to_string())
        })
}

/// Whether `dir` holds every archive for `target` — the question the set rule
/// asks of each search directory in turn.
fn holds_whole_set(target: &TargetSpec, dir: &Path) -> bool {
    ARCHIVES
        .iter()
        .all(|(stem, _)| dir.join(lib_file_name(target, stem)).exists())
}

/// Every directory an archive is looked for in, in the order the per-archive
/// search takes them: the four relocatable layouts around the executable,
/// then `AXLE_LIB_DIR`.
///
/// One list, read by both the set rule and the per-archive search, so the two
/// cannot disagree about where an archive may live.
fn search_directories() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::with_capacity(5);
    if let Ok(exe) = env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            dirs.push(exe_dir.to_path_buf());
            dirs.push(exe_dir.join("lib"));
            if let Some(parent) = exe_dir.parent() {
                dirs.push(parent.to_path_buf());
                dirs.push(parent.join("lib").join("axle"));
            }
        }
    }
    if let Some(lib_dir) = env::var_os(libraries::LIB_DIR_ENV) {
        dirs.push(PathBuf::from(lib_dir));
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

/// Pre-flight check: verify the runtime libraries are reachable
/// before any LLVM work runs. Called from
/// [`crate::compiler::Compiler::compile_hir_to_binary`] so a missing
/// staticlib surfaces as a typed `RuntimeLibNotFound` instead of
/// `LLVM error: Failed to emit binary: …` from a doomed link step.
pub(crate) fn verify_runtime_libs_available(target: &TargetSpec) -> Result<(), CodegenError> {
    runtime_lib_paths(target).map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::{fs, process};

    /// The set rule is what keeps one build from mixing two toolchains, and the
    /// question it asks of each search directory is all-or-nothing. A partial
    /// tree is not hypothetical: it is the shape every checkout has the moment
    /// an archive is added, and a directory that answered for the ones it had
    /// would take the missing one from somewhere else.
    ///
    /// Driven off [`ARCHIVES`] rather than a list written here, so a fifth
    /// archive is covered by this test the day it is declared — a test that
    /// named the set itself would keep passing while the set grew past it.
    #[test]
    fn a_directory_holds_the_set_only_when_it_holds_every_archive() {
        let dir = env::temp_dir().join(format!("axle_libset_{}", process::id()));
        let _ = fs::create_dir_all(&dir);
        let linux = TargetSpec::new(Platform::Linux, Arch::X86_64);
        for (stem, _) in ARCHIVES {
            let _ = fs::remove_file(dir.join(lib_file_name(&linux, stem)));
        }

        // Every archive but the last: a partial tree, and not the set.
        let (last, rest) = ARCHIVES.split_last().expect("the set is never empty");
        for (stem, _) in rest {
            fs::write(dir.join(lib_file_name(&linux, stem)), b"!<arch>\n").expect("write");
            assert!(
                !holds_whole_set(&linux, &dir),
                "a directory missing {} answered as the whole set",
                last.0
            );
        }

        fs::write(dir.join(lib_file_name(&linux, last.0)), b"!<arch>\n").expect("write");
        assert!(
            holds_whole_set(&linux, &dir),
            "every archive beside each other is the set"
        );

        // And the Windows names are a different set in the same directory:
        // the suffix comes from the target, so a cross-compile does not
        // satisfy itself with the host's archives.
        let windows = TargetSpec::new(Platform::Windows, Arch::X86_64);
        assert!(!holds_whole_set(&windows, &dir));

        let _ = fs::remove_dir_all(&dir);
    }

    /// A full-path override names one archive on purpose, so the set rule
    /// stands down rather than ignoring it.
    #[test]
    fn a_full_path_override_disables_the_set_rule() {
        let linux = TargetSpec::new(Platform::Linux, Arch::X86_64);
        unsafe {
            env::set_var(libraries::TLS_PATH_ENV, "/nonexistent/libaxle_tls.a");
        }
        let answered = whole_set_in_one_directory(&linux);
        unsafe {
            env::remove_var(libraries::TLS_PATH_ENV);
        }
        assert!(answered.is_none(), "an override is deliberate");
    }

    use super::*;
    use crate::target::{Arch, Platform};

    /// A full-path override wins over an archive of the same name beside the
    /// executable. The stub is written into the test binary's parent — the
    /// `cargo test` layout the relocatable search reads — so the shadowing
    /// archive exists whatever else the tree holds.
    #[test]
    fn test_find_axle_lib_full_path_override_wins_over_the_exe_adjacent_archive() {
        let linux = TargetSpec::new(Platform::Linux, Arch::X86_64);
        let stem = "axle_override_precedence_stub";
        let exe = env::current_exe().expect("the test binary has a path");
        let beside = exe
            .parent()
            .and_then(Path::parent)
            .expect("a test binary sits two levels deep")
            .join(lib_file_name(&linux, stem));
        fs::write(&beside, b"!<arch>\n").expect("write the shadowing stub");
        let chosen = env::temp_dir().join(format!("axle_override_{}.a", process::id()));
        fs::write(&chosen, b"!<arch>\n").expect("write the override");
        unsafe {
            env::set_var(libraries::REACTOR_PATH_ENV, &chosen);
        }

        let found = find_axle_lib(&linux, stem, libraries::REACTOR_PATH_ENV);

        unsafe {
            env::remove_var(libraries::REACTOR_PATH_ENV);
        }
        let _ = fs::remove_file(&beside);
        let _ = fs::remove_file(&chosen);
        assert_eq!(
            found.expect("both candidates exist"),
            chosen.display().to_string()
        );
    }

    /// `find_axle_lib` must pick the library suffix from the
    /// **target**, not the host, so cross-compile finds the right
    /// library. Exercise both Windows (`.lib`) and Unix
    /// (`libaxle_stdlib.a`) suffix selection.
    #[test]
    fn find_axle_lib_suffix_follows_target_not_host() {
        // SAFETY: `std::env::set_var` is `unsafe` in Rust 2024; we
        // isolate the mutation to this test and restore afterwards.
        #[allow(unused_unsafe)]
        unsafe {
            env::remove_var(libraries::STDLIB_PATH_ENV);
        }

        // Force AXLE_LIB_DIR to a directory that doesn't contain
        // our stub so the lookup fails and the error message names
        // the target-shaped lib_name.
        let lib_dir = env::temp_dir().display().to_string();
        unsafe {
            env::set_var(libraries::LIB_DIR_ENV, &lib_dir);
        }

        let windows = TargetSpec::new(Platform::Windows, Arch::X86_64);
        let linux = TargetSpec::new(Platform::Linux, Arch::X86_64);

        // Use a stem no real Axle staticlib uses, otherwise the
        // `<exe_dir>/..` lookup would find the genuine
        // `axle_stdlib.lib` in `target/{profile}/` and the test
        // would no longer reach the failure branch.
        let stem = "nonexistent_axle_stub_lib";

        let win_err = find_axle_lib(&windows, stem, libraries::STDLIB_PATH_ENV)
            .expect_err("should fail for nonexistent stub");
        let linux_err = find_axle_lib(&linux, stem, libraries::STDLIB_PATH_ENV)
            .expect_err("should fail for nonexistent stub");

        let win_msg = format!("{}", win_err);
        let linux_msg = format!("{}", linux_err);
        assert!(
            win_msg.contains("nonexistent_axle_stub_lib.lib"),
            "windows target should look for `.lib`, got {}",
            win_msg
        );
        assert!(
            linux_msg.contains("libnonexistent_axle_stub_lib.a"),
            "unix target should look for `lib{{stem}}.a`, got {}",
            linux_msg
        );

        unsafe {
            env::remove_var(libraries::LIB_DIR_ENV);
        }
    }
}
