//! Stage 2 of binary emission: native object file → executable.
//!
//! Selects the linker by **target** (not host), so a cross-compile to a
//! Windows target links a PE image even from a Linux runner.
//!
//! The platforms reach lld differently, on purpose. A Windows image is linked
//! **in the compiler's process**, by the [`CoffLinker`] the caller lends: the
//! argv from [`argv::windows`] is already the complete `lld-link` command line,
//! and not spawning a subprocess lets a user compile without `lld-link.exe` on
//! `PATH`. The linker is lent, not owned, so this crate links against no back
//! end.
//!
//! On Unix, lld is driven through the C compiler (`cc / gcc / clang`), which
//! injects `crt1.o / crti.o / crtn.o`, the dynamic linker and the system
//! library search paths. `-fuse-ld=lld` uses the short name because gcc
//! rejects absolute paths there; when PATH only has a versioned `ld.lld-NN`, an
//! unversioned `ld.lld` symlink goes in the scratch dir and `-B<scratch>` lets
//! the driver find it.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use axle_common::relocation::Reloc;
use axle_common::target::Target;

use crate::error::{link_failed, msg, LinkError};
use crate::lib_lookup::RuntimeArchives;
use crate::system_libs::{HostPaths, SystemLibs};

mod argv;
mod driver;
mod flags;
pub use flags::ENV_AXLE_DEBUG_INFO;

use driver::{ensure_unversioned_lld_alias, pick_cc_driver};
use flags::SymbolRetention;

/// External libraries to link beyond the always-present runtime/system set,
/// and the directories searched for them
/// (`--link-lib` / `--lib-path`, the manifest's `[link]` table, and the
/// libraries the program's `extern "C" from "…"` blocks name).
#[derive(Clone, Debug, Default)]
pub struct LinkConfig {
    /// Library names without platform decoration: `SDL2` becomes
    /// `/DEFAULTLIB:SDL2.lib` on Windows and `-lSDL2` on Unix.
    pub libs: Vec<String>,
    /// Directories searched for those libraries (`/LIBPATH:` / `-L`).
    pub paths: Vec<String>,
}

/// The linker inputs both platform paths share: the objects, the output, and
/// every Axle staticlib (`lib_lookup::ARCHIVES`).
struct LinkInputs<'a> {
    /// The user objects in the caller's order: several when the program was
    /// split across codegen units, always ahead of the archives below.
    objects: &'a [PathBuf],
    output: &'a Path,
    /// Whether the image keeps the names a profiler resolves addresses with.
    /// Read from the environment once, by the entry point, so the argv builders
    /// stay a function of their inputs.
    symbols: SymbolRetention,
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

/// Why the in-process linker produced no image.
#[derive(Debug)]
pub enum LldRefusal {
    /// The linker refused the link. Carries its report.
    LinkFailed(String),
    /// The linker cannot serve this link at all. Carries its report.
    Unusable(String),
}

/// The linker a Windows image is linked by, run inside the compiler.
///
/// Implemented by whoever holds LLD: handing it in keeps the link line, the
/// archive search and the toolchain diagnostics free of any back end.
pub trait CoffLinker {
    /// Run `lld-link` over a complete command line.
    fn link(&self, argv: &[OsString]) -> Result<(), LldRefusal>;
}

/// One link: what goes in, where the image goes, and who links a Windows one.
pub struct LinkRequest<'a> {
    pub target: &'a Target,
    /// Owned by the caller (usually the directory holding the objects); the
    /// Unix path may drop its `ld.lld` alias there.
    pub scratch_dir: &'a Path,
    /// Handed to the linker in this order, ahead of the Axle archives.
    pub objects: &'a [PathBuf],
    pub output: &'a Path,
    pub reloc: Reloc,
    pub link: &'a LinkConfig,
    pub coff_linker: &'a dyn CoffLinker,
}

/// Link the user objects into an executable.
pub fn link_to_executable(request: &LinkRequest<'_>) -> Result<(), LinkError> {
    let LinkRequest {
        target,
        scratch_dir,
        objects,
        output,
        reloc,
        link,
        coff_linker,
    } = *request;

    // Resolved as a set, so the line cannot mix archives from two builds.
    let [axle_stdlib, axle_runtime, axle_tls, axle_reactor] =
        RuntimeArchives::locate(target)?.paths;
    let inputs = LinkInputs {
        objects,
        output,
        symbols: SymbolRetention::from_environment(),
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
        return coff_linker
            .link(&argv::windows(&inputs, link, &system))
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
        .map_err(|e| link_failed(msg::linker_spawn_failed(e)))?;

    if !result.status.success() {
        clear_partial_output(output);
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(link_failed(msg::linker_exit_failed(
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
fn failed_link(output: &Path, err: LldRefusal, system: &SystemLibs, host: &HostPaths) -> LinkError {
    clear_partial_output(output);
    match err {
        LldRefusal::LinkFailed(report) => system
            .missing_toolchain(&report, host)
            .unwrap_or_else(|| link_failed(msg::lld_link_failed(&report))),
        LldRefusal::Unusable(report) => link_failed(msg::lld_unusable(&report)),
    }
}

/// Remove an image a failed link may have half-written.
///
/// Best-effort: reporting a cleanup error would replace the linker's own
/// diagnostic with a note about a file that may not exist.
fn clear_partial_output(output: &Path) {
    let _ = fs::remove_file(output);
}

#[cfg(test)]
#[path = "linker_tests.rs"]
mod tests;
