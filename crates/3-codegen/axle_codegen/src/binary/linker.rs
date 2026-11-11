//! Stage 2 of binary emission: native object file → executable.
//!
//! Selects the linker by **target** (not host), so a cross-compile to a
//! Windows target links a PE image even from a Linux runner.
//!
//! The platforms reach lld differently, on purpose. A Windows image is linked
//! **in this process** through [`axle_codegen_kernel::machine::lld_link`]: the
//! argv from `argv::windows` is already the complete `lld-link` command line,
//! and not spawning a subprocess lets a user compile without `lld-link.exe` on
//! `PATH`.
//!
//! On Unix, lld is driven through the C compiler (`cc / gcc / clang`), which
//! injects `crt1.o / crti.o / crtn.o`, the dynamic linker and the system
//! library search paths. `-fuse-ld=lld` uses the short name because gcc
//! rejects absolute paths there; when PATH only has a versioned `ld.lld-NN`, an
//! unversioned `ld.lld` symlink goes in the scratch dir and `-B<scratch>` lets
//! the driver find it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use axle_codegen_kernel::machine::{self, LldError, LldFlavor, Reloc};

use crate::binary::system_libs::{HostPaths, SystemLibs};
use crate::error::{emit_err, msg, CodegenError};
use crate::target::TargetSpec;

mod argv;
mod flags;
pub use flags::ENV_AXLE_DEBUG_INFO;

/// External libraries to link beyond the always-present runtime/system set,
/// and the directories searched for them (`Compiler::with_link_lib` /
/// `with_lib_path`, fed by `--link-lib` / `--lib-path` and the manifest's
/// `[link]` table).
#[derive(Clone, Debug, Default)]
pub struct LinkConfig {
    /// Library names without platform decoration: `SDL2` becomes
    /// `/DEFAULTLIB:SDL2.lib` on Windows and `-lSDL2` on Unix.
    pub libs: Vec<String>,
    /// Directories searched for those libraries (`/LIBPATH:` / `-L`).
    pub paths: Vec<String>,
}

// ── Unix linker (cc -fuse-ld=lld) ────────────────────────────────────

const UNIX_DRIVERS: &[&str] = &["cc", "gcc", "clang"];

/// `ld.lld` candidates, preference order. Distros split the LLD
/// binary across versioned names: `lld-NN` ships only `ld.lld-NN`,
/// the meta `lld` package owns the unversioned alias. LLD is
/// version-independent at the ELF link level (a v14 lld links v18
/// LLVM object files fine), so we accept any version on PATH.
const LD_LLD_CANDIDATES: &[&str] = &[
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
const LD_LLD_UNVERSIONED: &str = "ld.lld";

/// The linker inputs both platform paths share: the objects, the output, and
/// every Axle staticlib (`lib_lookup::ARCHIVES`).
struct LinkInputs<'a> {
    /// The user objects in the caller's order: several when the program was
    /// split across codegen units, always ahead of the archives below.
    objects: &'a [PathBuf],
    output: &'a Path,
    axle_stdlib: &'a str,
    axle_runtime: &'a str,
    /// The IO event queue (epoll / kqueue / IOCP), linked on every build and
    /// pulled only by programs naming an `axle_reactor_*` symbol. After
    /// `axle_runtime`, for the reason `axle_tls` gives.
    axle_reactor: &'a str,
    /// TLS for `https://`, linked on every build and pulled only by programs
    /// naming an `__axle_tls_*` symbol: the linker's unit of inclusion is the
    /// object, so an unreferenced archive weighs nothing.
    ///
    /// **This and [`axle_reactor`](Self::axle_reactor) come after
    /// `axle_runtime`, and that is load-bearing.** Each archive is a Rust
    /// `staticlib` carrying its own `__rust_alloc` shim, and the linker takes
    /// the symbol from the first archive that defines it. The stdlib's routes
    /// to `axle_runtime`'s libc allocator, while `axle_tls` and `axle_reactor`
    /// are built against `std` and route to its default. Moving either ahead of
    /// the runtime would silently put the system allocator back, and a block
    /// crossing the two heaps would be freed by the wrong one.
    axle_tls: &'a str,
}

/// Link the user objects into an executable. The caller owns `scratch_dir`
/// (usually the dir holding the objects); the Unix path may drop its `ld.lld`
/// alias there.
pub(super) fn link_to_executable(
    target: &TargetSpec,
    scratch_dir: &Path,
    objects: &[PathBuf],
    output: &Path,
    reloc: Reloc,
    link: &LinkConfig,
) -> Result<(), CodegenError> {
    // Resolved as a set, so the line cannot mix archives from two builds; see
    // `TargetSpec::runtime_lib_paths`.
    let [axle_stdlib, axle_runtime, axle_tls, axle_reactor] = target.runtime_lib_paths()?;
    let inputs = LinkInputs {
        objects,
        output,
        axle_stdlib: &axle_stdlib,
        axle_runtime: &axle_runtime,
        axle_reactor: &axle_reactor,
        axle_tls: &axle_tls,
    };

    if target.is_windows() {
        // No subprocess: LLD is linked into this compiler and the argv is
        // lld-link's command line. A failed link is LLD's own report.
        let host = HostPaths::from_environment();
        let system = SystemLibs::locate(target, &host)?;
        return machine::lld_link(LldFlavor::Coff, &argv::windows(&inputs, link, &system))
            .map_err(|e| failed_link(output, e, &system, &host));
    }

    let driver = pick_cc_driver()?;
    let alias_dir = ensure_unversioned_lld_alias(scratch_dir)?;
    let mut cmd = Command::new(driver);
    cmd.args(argv::unix(
        target,
        &inputs,
        reloc,
        alias_dir.as_deref(),
        link,
    ));

    // `cmd.output()` has no timeout, so a hung lld hangs the compile; a
    // watchdog would cost a dependency or a thread-and-pipe pattern, too much
    // for so rare a hang.
    let result = cmd
        .output()
        .map_err(|e| emit_err(msg::linker_spawn_failed(e)))?;

    if !result.status.success() {
        clear_partial_output(output);
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(emit_err(msg::linker_exit_failed(
            stderr,
            result.status.code(),
        )));
    }

    Ok(())
}

/// Turn a refusal from the in-process linker into a diagnostic and leave no
/// executable behind: a caller that tests for the file rather than the status
/// must not find a truncated one.
///
/// A link refused for want of a system library is a missing toolchain, not a
/// defect in the program: it gets the refusal that says what to install.
fn failed_link(
    output: &Path,
    err: LldError,
    system: &SystemLibs,
    host: &HostPaths,
) -> CodegenError {
    clear_partial_output(output);
    match err {
        LldError::LinkFailed(report) => system
            .missing_toolchain(&report, host)
            .unwrap_or_else(|| emit_err(msg::lld_link_failed(&report))),
        LldError::Unusable(report) => emit_err(msg::lld_unusable(&report)),
    }
}

/// Remove an image a failed link may have half-written.
///
/// Best-effort: reporting a cleanup error would replace the linker's own
/// diagnostic with a note about a file that may not exist.
fn clear_partial_output(output: &Path) {
    let _ = fs::remove_file(output);
}

// ── Unix ─────────────────────────────────────────────────────────────

/// The first of cc, gcc, clang on `PATH`. The driver supplies the CRT objects,
/// dynamic linker and system libs a per-distro table would otherwise carry.
///
/// The Unix entry point is `_start` from crt1.o, which calls `main` then
/// `exit()`; forcing `-e main` would skip CRT init and segfault.
fn pick_cc_driver() -> Result<&'static str, CodegenError> {
    for driver in UNIX_DRIVERS {
        if find_on_path(&[*driver]).is_some() {
            return Ok(*driver);
        }
    }
    Err(emit_err(msg::cc_driver_not_found()))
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
fn ensure_unversioned_lld_alias(scratch_dir: &Path) -> Result<Option<PathBuf>, CodegenError> {
    let lld = locate_ld_lld()?;
    if lld.file_name().and_then(|n| n.to_str()) == Some(LD_LLD_UNVERSIONED) {
        return Ok(None);
    }
    let alias = scratch_dir.join(LD_LLD_UNVERSIONED);
    // A crashed run with the same PID could have left a stale symlink.
    let _ = fs::remove_file(&alias);
    create_lld_alias(&lld, &alias)
        .map_err(|e| emit_err(msg::linker_alias_failed(alias.display(), lld.display(), e)))?;
    Ok(Some(scratch_dir.to_path_buf()))
}

fn locate_ld_lld() -> Result<PathBuf, CodegenError> {
    find_on_path(LD_LLD_CANDIDATES).ok_or_else(|| emit_err(msg::ld_lld_not_found()))
}

#[cfg(unix)]
fn create_lld_alias(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn create_lld_alias(_target: &Path, _link: &Path) -> std::io::Result<()> {
    // A non-Unix host linking for a Unix target has no symlink to make; the
    // refusal keeps the compiler building on such hosts.
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "ld.lld aliasing is only meaningful on Unix",
    ))
}

// ── Common utility ───────────────────────────────────────────────────

/// A `which` over `$PATH`: the first candidate, in candidate order, that
/// resolves to a file, without spawning a process per probe.
fn find_on_path(candidates: &[&str]) -> Option<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unversioned_ld_lld_is_recognised_by_filename() {
        // The aliasing decision is `file_name() == "ld.lld"`.
        let p = PathBuf::from("/usr/local/bin/ld.lld");
        assert_eq!(
            p.file_name().and_then(|n| n.to_str()),
            Some(LD_LLD_UNVERSIONED)
        );

        let p = PathBuf::from("/usr/bin/ld.lld-18");
        assert_ne!(
            p.file_name().and_then(|n| n.to_str()),
            Some(LD_LLD_UNVERSIONED)
        );
    }

    /// A candidate on no `$PATH` entry resolves to `None`, the branch behind
    /// `cc_driver_not_found` / `ld_lld_not_found`.
    #[test]
    fn find_on_path_returns_none_for_absent_candidate() {
        let found = find_on_path(&["axle_definitely_not_a_real_binary_xyz_42"]);
        assert!(
            found.is_none(),
            "an absent candidate must resolve to None, got {found:?}"
        );
    }
}
