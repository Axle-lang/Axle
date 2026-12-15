//! The harness of the tests that run the real `axle` executable over a small
//! program and read what it answers: the scratch source, the `build` and
//! `check` invocations, and the verdict on a refusal.
//!
//! Entry: a source and the flags under test. Exit: the process [`Output`], with
//! the scratch files removed. Nothing here asserts on a particular diagnostic;
//! [`assert_refused`] only holds the one property every refusal shares, that it
//! is the compiler's own answer and not LLVM speaking through it.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use crate::support::workspace_root;

/// A program that compiles; only the flag under test can make the build fail.
pub(crate) const PROGRAM: &str = "fn main() : i32 { return 0; }\n";

/// What LLVM prints for a feature it does not know and builds without.
pub(crate) const LLVM_WARNING_MARK: &str = "not a recognized feature";

/// What LLVM prints when it aborts the process on a value it cannot build for.
pub(crate) const LLVM_ABORT_MARK: &str = "LLVM ERROR";

/// The exit status of a compile the compiler refuses with a diagnostic.
pub(crate) const REFUSED_EXIT: i32 = 1;

fn axle() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_axle"));
    command.current_dir(workspace_root());
    command
}

/// Write `source` under a scratch directory of this process as `<tag>.axle`.
/// A tag names one test, so two tests running at once never share a file.
fn scratch_source(source: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("axle_cli_run_{}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch directory");
    let path = dir.join(format!("{tag}.axle"));
    fs::write(&path, source).expect("write the program");
    path
}

/// Run `axle build` over `source` with `flags`.
pub(crate) fn build_source(source: &str, flags: &[&str], tag: &str) -> Output {
    let path = scratch_source(source, tag);
    let binary = path.with_extension("out");
    let output = axle()
        .arg("build")
        .arg(&path)
        .arg("-o")
        .arg(&binary)
        .args(flags)
        .output()
        .expect("run axle build");
    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(&binary);
    output
}

/// Run `axle build` over [`PROGRAM`] with `flags`.
pub(crate) fn build_with(flags: &[&str], tag: &str) -> Output {
    build_source(PROGRAM, flags, tag)
}

/// Run `axle check` over `source` with `flags`.
pub(crate) fn check_source(source: &str, flags: &[&str], tag: &str) -> Output {
    let path = scratch_source(source, tag);
    let output = axle()
        .arg("check")
        .arg(&path)
        .args(flags)
        .output()
        .expect("run axle check");
    let _ = fs::remove_file(&path);
    output
}

/// What the process wrote to stdout.
pub(crate) fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// What the process wrote to stderr.
pub(crate) fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A refusal that comes from the compiler's own check, not from LLVM: the
/// diagnostic's exit status, and neither of LLVM's two ways of objecting. The
/// stderr is returned for the assertions that name the diagnostic.
pub(crate) fn assert_refused(out: &Output) -> String {
    let stderr = stderr_of(out);
    assert_eq!(out.status.code(), Some(REFUSED_EXIT), "{out:?}");
    assert!(!stderr.contains(LLVM_WARNING_MARK), "{stderr}");
    assert!(!stderr.contains(LLVM_ABORT_MARK), "{stderr}");
    stderr
}
