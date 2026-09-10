//! Test-support: RAII owner of a compiled test executable.
//!
//! The compile-and-run harnesses assert on the *behaviour* of the binary
//! Axle produces — the exit code is the anti-double-free tripwire — so the
//! link step needs a real, seekable file on disk. It needs it only for the
//! span of one `Command` spawn.
//!
//! This guard ties the artefact's lifetime to a Rust value, so the file is
//! removed on every exit path: the nominal one, the `?` that bails on a
//! spawn error, and the `panic!` an assertion failure raises — which a
//! trailing `fs::remove_file` never reaches. A run killed from outside
//! (Ctrl-C, IDE stop) still leaves the file; the per-run unique filenames
//! its owners build keep such an orphan from blocking the next link.
//!
//! Entry: [`ScratchExe::new`] (adopt a path) / [`ScratchExe::path`].

use std::fs;
use std::path::{Path, PathBuf};

/// A compiled test executable that deletes itself when dropped.
pub(crate) struct ScratchExe {
    path: PathBuf,
}

impl ScratchExe {
    /// Adopt `path` as this run's executable. Built *before* the compile
    /// call so a failed link — which can still leave a partial output —
    /// is cleaned up on the same guarantee as a successful one.
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// The executable's path, for `Command::new` and diagnostics.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchExe {
    /// Best-effort: an orphan process from a killed run may still hold the
    /// file open, and a missing file is the nominal case when the compile
    /// never produced one. Neither is worth failing a test over.
    ///
    /// The containing directory is deliberately left in place. Removing it
    /// once empty would race a concurrent worker that has created it but
    /// whose linker has not yet written its output — the harnesses run
    /// their `#[test]` fns on parallel threads against a shared directory.
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
