//! The per-build scratch directory and the object files inside it.
//!
//! Owns two things a build must not get wrong: the directory is removed even
//! when an outer `?` short-circuits past the cleanup site, and two concurrent
//! compiles in one process never pick the same leaf name.

use std::path::{Path, PathBuf};
use std::time::{self, SystemTime};
use std::{env, fs, process, thread};

use axle_codegen_lower::error::{emit_err, CodegenError};
use axle_common::abi::libraries;

use crate::error::msg;
use axle_common::target::Target;

/// Leaf name every emitted object shares; a split build appends its unit index
/// before the extension.
const OBJ_FILE_STEM: &str = "module";
const OBJ_EXT_WINDOWS: &str = "obj";
const OBJ_EXT_UNIX: &str = "o";

const BUILD_DIR_PREFIX: &str = "build_";

/// Where the `index`-th object of a build lands inside its scratch dir.
///
/// Index 0 keeps the name a one-object build has always used, so a build that
/// emits a single object produces the same linker command line it did before
/// codegen units existed.
pub(crate) fn object_path(scratch: &Path, target: &Target, index: usize) -> PathBuf {
    let ext = if target.is_windows() {
        OBJ_EXT_WINDOWS
    } else {
        OBJ_EXT_UNIX
    };
    if index == 0 {
        scratch.join(format!("{OBJ_FILE_STEM}.{ext}"))
    } else {
        scratch.join(format!("{OBJ_FILE_STEM}.{index}.{ext}"))
    }
}

/// RAII guard for the per-build scratch directory: `Drop` removes the
/// directory even when an outer `?` short-circuits past the explicit
/// cleanup site.
pub(super) struct TempBuildDir {
    path: PathBuf,
}

impl TempBuildDir {
    pub(super) fn new() -> Result<Self, CodegenError> {
        let path = create_temp_dir()?;
        Ok(Self { path })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempBuildDir {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.path) {
            eprintln!(
                "Warning: Failed to clean up temporary directory {:?}: {}",
                self.path, e
            );
        }
    }
}

/// Allocate a per-build scratch directory for object + linker
/// artefacts. The leaf name combines PID + thread id + a
/// monotonically incremented sequence + a nanosecond timestamp
/// so multiple concurrent compiles in the same process can never
/// collide — important for the parallel test harnesses
/// (`crates/6-tools/axle_cli/tests/euler.rs`) that drive several compiles at
/// once.
///
/// PID disambiguates against other `axle` invocations; thread id
/// plus sequence guarantee uniqueness inside one process even
/// when the system clock has too coarse a resolution to
/// distinguish two near-simultaneous calls. The timestamp is
/// kept for human debuggability of leftover scratch directories.
fn create_temp_dir() -> Result<PathBuf, CodegenError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let temp_base = env::temp_dir().join(libraries::BUILD_SCRATCH_BASE);
    fs::create_dir_all(&temp_base).map_err(|e| emit_err(msg::temp_dir_create_failed(e)))?;

    let nonce = SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    // ThreadId's Debug repr is `ThreadId(N)` — strip the wrapper
    // so the leaf path stays filesystem-friendly.
    let tid = format!("{:?}", thread::current().id());
    let tid_num: String = tid.chars().filter(|c| c.is_ascii_digit()).collect();
    let unique_dir = temp_base.join(format!(
        "{}{}_t{}_s{}_{}",
        BUILD_DIR_PREFIX,
        process::id(),
        tid_num,
        seq,
        nonce
    ));
    fs::create_dir_all(&unique_dir).map_err(|e| emit_err(msg::unique_temp_dir_create_failed(e)))?;

    Ok(unique_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::target::{Arch, Platform};

    #[test]
    fn test_create_temp_dir_makes_a_directory() {
        let result = create_temp_dir();
        assert!(result.is_ok());
        if let Ok(dir) = result {
            assert!(dir.exists());
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// The guard removes the directory it created — a build that failed part
    /// way must not leave object files behind.
    #[test]
    fn test_temp_build_dir_removes_itself_on_drop() {
        let path = {
            let dir = TempBuildDir::new().expect("scratch dir must be creatable");
            let path = dir.path().to_path_buf();
            assert!(path.is_dir());
            path
        };
        assert!(!path.exists(), "the scratch dir must not outlive its guard");
    }

    /// Unit 0 keeps the historical single-object name, and every later unit is
    /// a distinct path: two units sharing one name would overwrite each
    /// other's object and the link would silently drop half the program.
    #[test]
    fn test_object_path_names_unit_zero_as_before_and_the_rest_apart() {
        let windows = Target {
            os: Platform::Windows,
            arch: Arch::X86_64,
        };
        let linux = Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        };
        let dir = Path::new("scratch");
        assert!(object_path(dir, &windows, 0).ends_with("module.obj"));
        assert!(object_path(dir, &linux, 0).ends_with("module.o"));
        assert!(object_path(dir, &linux, 3).ends_with("module.3.o"));
        let paths: Vec<PathBuf> = (0..4).map(|i| object_path(dir, &linux, i)).collect();
        let mut unique = paths.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), paths.len(), "each unit needs its own path");
    }
}
