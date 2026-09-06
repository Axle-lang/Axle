//! Stage 2 of binary emission: native object file → executable.
//!
//! Selects the linker by **target** (not host), so a cross-compile to a
//! Windows target links a PE image even from a Linux runner.
//!
//! The two platforms reach lld differently, and the asymmetry is deliberate.
//! A Windows image is linked **in this process**, through
//! [`axle_codegen_kernel::lld`]: the argv this module builds is already the
//! complete `lld-link` command line, so there is nothing for a subprocess to
//! add — and not spawning one is what lets a user compile without
//! `lld-link.exe` on their `PATH`.
//!
//! On Unix we drive lld through the C compiler (`cc / gcc / clang`),
//! so the driver injects `crt1.o / crti.o / crtn.o`, the dynamic
//! linker, and the system library search paths. lld stays the actual
//! linker via `-fuse-ld=lld` (short name — gcc rejects absolute paths
//! there). When PATH only has a versioned `ld.lld-NN`, we drop an
//! unversioned `ld.lld` symlink in the scratch tempdir and pass
//! `-B<scratch>` so the driver finds it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use inkwell::targets::RelocMode;

use axle_codegen_kernel::lld as kernel_lld;

use crate::error::{emit_err, CodegenError};
use crate::target::TargetSpec;

mod argv;
mod flags;
pub use flags::ENV_AXLE_DEBUG_INFO;

/// External libraries to link beyond the always-present runtime/system
/// set, plus the directories to search for them. Populated from
/// `Compiler::with_link_lib` / `with_lib_path` (which the CLI fills from
/// `--link-lib` / `--lib-path` and the project manifest's `[link]`
/// table). Empty by default, so an ordinary build is unchanged.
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

/// The per-invocation linker inputs shared by both platform paths: the
/// object files, the output executable, and the three Axle staticlibs.
struct LinkInputs<'a> {
    /// The user objects, in the order the caller produced them. Several when
    /// the program was split across codegen units, one otherwise — and always
    /// ahead of the three archives below.
    objects: &'a [PathBuf],
    output: &'a Path,
    axle_stdlib: &'a str,
    axle_runtime: &'a str,
    /// The IO event queue (epoll / kqueue / IOCP). Passed on every link and
    /// pulled by none but the programs that name an `axle_reactor_*` symbol.
    ///
    /// **After `axle_runtime`, for the reason its neighbour below gives.**
    axle_reactor: &'a str,
    /// TLS for `https://`. Passed on every link and pulled by none but the
    /// programs that name an `__axle_tls_*` symbol — the linker's unit of
    /// inclusion is the object, so an unreferenced archive weighs nothing.
    ///
    /// **This and [`axle_reactor`](Self::axle_reactor) come after
    /// `axle_runtime`, and that is load-bearing.** Every one of these archives
    /// is a Rust `staticlib`, so each carries its own `__rust_alloc` shim; the
    /// linker resolves the symbol from the first archive that defines it and
    /// never pulls the others'. The stdlib's routes to `axle_runtime`'s libc
    /// allocator, while `axle_tls` and `axle_reactor` are built against `std`
    /// and route to its default — so this order is what keeps one heap in the
    /// process. Moving either ahead of the runtime would put the system
    /// allocator back, silently, and a program that crossed a block between
    /// the two heaps would free it with the wrong one.
    axle_tls: &'a str,
}

/// Link the user object files into an executable. Caller owns `scratch_dir`
/// (typically the same dir holding them); the linker stage may drop helper
/// symlinks there.
pub(super) fn link_to_executable(
    target: &TargetSpec,
    scratch_dir: &Path,
    objects: &[PathBuf],
    output: &Path,
    reloc: RelocMode,
    link: &LinkConfig,
) -> Result<(), CodegenError> {
    // Resolved as a set, so the link line cannot mix a stdlib from one build
    // with a TLS archive from another — see `lib_lookup::runtime_lib_paths`.
    let [axle_stdlib, axle_runtime, axle_tls, axle_reactor] = super::runtime_lib_paths(target)?;
    let inputs = LinkInputs {
        objects,
        output,
        axle_stdlib: &axle_stdlib,
        axle_runtime: &axle_runtime,
        axle_reactor: &axle_reactor,
        axle_tls: &axle_tls,
    };

    if target.is_windows() {
        // No subprocess: the argv below *is* lld-link's command line, and LLD
        // is linked into this compiler. A failed link is LLD's own report.
        return kernel_lld::link(kernel_lld::Flavor::Coff, &argv::windows(&inputs, link))
            .map_err(|e| failed_link(output, e));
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

    // `cmd.output()` blocks until the linker exits; there's no
    // built-in timeout. lld hangs are vanishingly rare in practice
    // (CI runs measured in seconds), and adding a watchdog needs
    // either a new dep (`wait-timeout`) or a thread+pipe pattern
    // that the std doesn't expose cleanly. Re-evaluate if a
    // production deployment hits a hang loop.
    let result = cmd
        .output()
        .map_err(|e| emit_err(crate::error::msg::linker_spawn_failed(e)))?;

    if !result.status.success() {
        clear_partial_output(output);
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(emit_err(crate::error::msg::linker_exit_failed(
            stderr,
            result.status.code(),
        )));
    }

    Ok(())
}

/// Turn a refusal from the in-process linker into a diagnostic, and leave no
/// executable behind.
///
/// The two halves belong together for the same reason they do on the spawning
/// path: a caller that tests for the file rather than for the status must not
/// find a truncated one.
fn failed_link(output: &Path, err: kernel_lld::LldError) -> CodegenError {
    clear_partial_output(output);
    match err {
        kernel_lld::LldError::LinkFailed(report) => {
            emit_err(crate::error::msg::lld_link_failed(&report))
        }
        kernel_lld::LldError::Unusable(report) => {
            emit_err(crate::error::msg::lld_unusable(&report))
        }
    }
}

/// Remove an image a failed link may have half-written.
///
/// Best-effort by design: a cleanup-path error has nothing actionable to
/// propagate, and reporting it would replace the linker's own diagnostic —
/// the one the user needs — with a note about a file that may not exist.
fn clear_partial_output(output: &Path) {
    let _ = fs::remove_file(output);
}

// ── Unix ─────────────────────────────────────────────────────────────

/// Pick a working C compiler driver. cc → gcc → clang in order; the
/// driver supplies CRT objects, dynamic linker, and system libs that
/// would otherwise need a per-distro lookup table.
///
/// Entry point on Unix is `_start` from crt1.o (calls `main`, then
/// `exit()`). Forcing `-e main` would skip CRT init and segfault.
fn pick_cc_driver() -> Result<&'static str, CodegenError> {
    for driver in UNIX_DRIVERS {
        if find_on_path(&[*driver]).is_some() {
            return Ok(*driver);
        }
    }
    Err(emit_err(crate::error::msg::cc_driver_not_found()))
}

/// Make sure an unversioned `ld.lld` is reachable to the C driver.
///
/// gcc's `-fuse-ld=` only accepts the short names `bfd / gold / lld
/// / mold` — absolute paths are rejected as unrecognized options
/// (clang accepts paths, gcc doesn't). We always pass the short
/// `-fuse-ld=lld` and rely on the driver to find a binary literally
/// named `ld.lld`. When PATH only has a versioned `ld.lld-NN` (e.g.
/// from Debian's `lld-18` package, which doesn't own the unversioned
/// alias), we drop a symlink named `ld.lld` into `scratch_dir` and
/// surface the dir so the caller can pass `-B<scratch_dir>` — gcc /
/// clang look in `-B` dirs first when resolving `ld.<flavour>`.
///
/// Returns `Some(scratch_dir)` only when the alias was needed.
fn ensure_unversioned_lld_alias(scratch_dir: &Path) -> Result<Option<PathBuf>, CodegenError> {
    let lld = locate_ld_lld()?;
    if lld.file_name().and_then(|n| n.to_str()) == Some(LD_LLD_UNVERSIONED) {
        return Ok(None);
    }
    let alias = scratch_dir.join(LD_LLD_UNVERSIONED);
    // PID-based scratch dir is per-process so collisions are rare,
    // but a prior crashed run with the same PID could leave a stale
    // symlink — clear it before recreating.
    let _ = fs::remove_file(&alias);
    create_lld_alias(&lld, &alias).map_err(|e| {
        emit_err(crate::error::msg::linker_alias_failed(
            alias.display(),
            lld.display(),
            e,
        ))
    })?;
    Ok(Some(scratch_dir.to_path_buf()))
}

fn locate_ld_lld() -> Result<PathBuf, CodegenError> {
    find_on_path(LD_LLD_CANDIDATES).ok_or_else(|| emit_err(crate::error::msg::ld_lld_not_found()))
}

#[cfg(unix)]
fn create_lld_alias(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn create_lld_alias(_target: &Path, _link: &Path) -> std::io::Result<()> {
    // Unreachable at runtime: this code path is gated on
    // `target.is_windows() == false`, which never holds on a
    // non-Unix host targeting Unix. Kept for cross-compilation of
    // the compiler itself.
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "ld.lld aliasing is only meaningful on Unix",
    ))
}

// ── Common utility ───────────────────────────────────────────────────

/// Lightweight `which`: walk `$PATH` for the first candidate that
/// resolves to a file. Avoids spawning a process per probe (which
/// `Command::new(...).arg("--version").output()` would do) and keeps
/// linker / driver detection on one consistent code path.
fn find_on_path(candidates: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for name in candidates {
        for dir in std::env::split_paths(&path_var) {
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
        // The branch that decides whether to alias is `file_name()
        // == "ld.lld"`. Guard against typos / casing drift.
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

    /// `find_on_path` is the linker/driver decision brick. A candidate
    /// that exists nowhere on `$PATH` must resolve to `None` rather than
    /// a bogus path — the error branch that drives `cc_driver_not_found` /
    /// `ld_lld_not_found`.
    #[test]
    fn find_on_path_returns_none_for_absent_candidate() {
        // A name that cannot plausibly exist as a binary on PATH.
        let found = find_on_path(&["axle_definitely_not_a_real_binary_xyz_42"]);
        assert!(
            found.is_none(),
            "an absent candidate must resolve to None, got {found:?}"
        );
    }
}
