//! A scratch directory nobody else can have made first.
//!
//! Entry: a base directory (the shared temp directory) and the name of the
//! command that wants a place to write. Exit: a directory this call created
//! exclusively, owner-only on Unix, or the last refusal. `axle run`, `axle
//! profile` and `axle toolchain status` each write files a later step reads
//! back or links, so none of them may build in a directory whose name a
//! neighbour could guess and plant.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

/// How many names [`create_private_dir`] tries before giving up.
const PRIVATE_DIR_ATTEMPTS: u32 = 16;

/// Permission bits of a private directory on Unix: its owner alone.
#[cfg(unix)]
const OWNER_ONLY_DIR_MODE: u32 = 0o700;

/// Create a fresh directory under `base` that nobody else made first, named
/// from `purpose`.
///
/// The name carries the pid and the clock, and the creation is exclusive
/// (`create_dir`, never `create_dir_all`): a directory another user planted
/// under a guessed name makes it fail with `AlreadyExists` and the next name
/// is tried, instead of files being written and read back inside a place the
/// planter controls. On Unix the directory is owner-only.
pub(crate) fn create_private_dir(base: &Path, purpose: &str) -> io::Result<PathBuf> {
    let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
    for attempt in 0..PRIVATE_DIR_ATTEMPTS {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let dir = base.join(format!("{purpose}_{}_{nanos:x}_{attempt}", process::id()));
        match create_owner_only_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = error,
            Err(error) => return Err(error),
        }
    }
    Err(last)
}

#[cfg(unix)]
fn create_owner_only_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    fs::DirBuilder::new().mode(OWNER_ONLY_DIR_MODE).create(dir)
}

#[cfg(not(unix))]
fn create_owner_only_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir(dir)
}

#[cfg(test)]
mod tests {
    use std::env;

    use super::*;

    #[test]
    fn test_create_private_dir_never_reuses_an_existing_directory() {
        let base = env::temp_dir().join(format!("axle_private_dir_test_{}", process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).expect("scratch base");

        let first = create_private_dir(&base, "axle_run").expect("first directory");
        let second = create_private_dir(&base, "axle_run").expect("second directory");
        assert_ne!(first, second, "two runs must not share a directory");
        assert!(
            create_owner_only_dir(&first).is_err(),
            "creation is exclusive"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_create_private_dir_names_the_purpose_and_skips_a_planted_name() {
        let base = env::temp_dir().join(format!("axle_private_dir_planted_{}", process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).expect("scratch base");
        // The name an unprivileged neighbour would guess from the pid alone.
        let guessed = base.join(format!("axle_toolchain_probe_{}", process::id()));
        fs::create_dir(&guessed).expect("a planted directory");

        let made = create_private_dir(&base, "axle_toolchain_probe").expect("a fresh directory");
        assert_ne!(made, guessed, "the planted directory must not be reused");
        assert!(
            made.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("axle_toolchain_probe_")),
            "the name says which command made it: {made:?}"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
