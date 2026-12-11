//! How the Unix path finds what it drives: the C compiler driver, `ld.lld`, and
//! the `ld.lld` alias a distro that ships only versioned binaries needs.
//!
//! Entry: the scratch directory a link may write an alias into. Exit: a driver
//! name, and the directory to pass as `-B` when an alias was needed. Every
//! failure is a [`LinkError`] naming what to install.

use std::path::{Path, PathBuf};
use std::{env, fs};

use crate::error::{link_failed, msg, LinkError};

pub(super) const UNIX_DRIVERS: &[&str] = &["cc", "gcc", "clang"];

/// `ld.lld` candidates, preference order. Distros split the LLD binary across
/// versioned names: `lld-NN` ships only `ld.lld-NN`, the meta `lld` package
/// owns the unversioned alias.
///
/// LLD is version-independent at the ELF link level (an older lld links newer
/// LLVM object files), so any version in this list is accepted.
pub(super) const LD_LLD_CANDIDATES: &[&str] = &[
    "ld.lld",
    "ld.lld-25",
    "ld.lld-24",
    "ld.lld-23",
    "ld.lld-22",
    "ld.lld-21",
    "ld.lld-20",
    "ld.lld-19",
    "ld.lld-18",
    "ld.lld-17",
    "ld.lld-16",
    "ld.lld-15",
    "ld.lld-14",
];
pub(super) const LD_LLD_UNVERSIONED: &str = "ld.lld";

/// The first of cc, gcc, clang on `PATH`. The driver supplies the CRT objects,
/// dynamic linker and system libs a per-distro table would otherwise carry.
///
/// The Unix entry point is `_start` from crt1.o, which calls `main` then
/// `exit()`; forcing `-e main` would skip CRT init and segfault.
pub(super) fn pick_cc_driver() -> Result<&'static str, LinkError> {
    for driver in UNIX_DRIVERS {
        if find_on_path(&[*driver]).is_some() {
            return Ok(*driver);
        }
    }
    Err(link_failed(msg::cc_driver_not_found()))
}

/// Make an unversioned `ld.lld` reachable to the C driver.
///
/// gcc's `-fuse-ld=` accepts only the short names `bfd / gold / lld / mold`
/// (clang accepts paths), so the driver must find a binary literally named
/// `ld.lld`. When PATH only has a versioned `ld.lld-NN` (Debian's `lld-18`
/// does not own the unversioned alias), a symlink goes in `scratch_dir`, which
/// the caller passes as `-B<scratch_dir>`: gcc and clang search `-B` dirs
/// first when resolving `ld.<flavour>`.
///
/// Returns `Some(scratch_dir)` only when the alias was needed.
pub(super) fn ensure_unversioned_lld_alias(
    scratch_dir: &Path,
) -> Result<Option<PathBuf>, LinkError> {
    let lld = locate_ld_lld()?;
    if lld.file_name().and_then(|n| n.to_str()) == Some(LD_LLD_UNVERSIONED) {
        return Ok(None);
    }
    let alias = scratch_dir.join(LD_LLD_UNVERSIONED);
    // A crashed run with the same PID could have left a stale symlink.
    let _ = fs::remove_file(&alias);
    create_lld_alias(&lld, &alias)
        .map_err(|e| link_failed(msg::linker_alias_failed(alias.display(), lld.display(), e)))?;
    Ok(Some(scratch_dir.to_path_buf()))
}

fn locate_ld_lld() -> Result<PathBuf, LinkError> {
    find_on_path(LD_LLD_CANDIDATES).ok_or_else(|| link_failed(msg::ld_lld_not_found()))
}

#[cfg(unix)]
pub(super) fn create_lld_alias(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
pub(super) fn create_lld_alias(_target: &Path, _link: &Path) -> std::io::Result<()> {
    // A non-Unix host linking for a Unix target has no symlink to make; the
    // refusal keeps the compiler building on such hosts.
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "ld.lld aliasing is only meaningful on Unix",
    ))
}

/// A `which` over `$PATH`: the first candidate, in candidate order, that
/// resolves to a file, without spawning a process per probe.
pub(super) fn find_on_path(candidates: &[&str]) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for name in candidates {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
