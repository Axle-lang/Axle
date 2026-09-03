//! Filesystem shims for `std/io/path` — the operations ISO C stdio cannot
//! express and whose platform names diverge.
//!
//! Built on raw syscalls rather than on `std::fs` / `std::path` /
//! `std::env`: an undefined `std` symbol in the object holding this crate's
//! `extern "C"` entry points is a **link edge** the linker follows in every
//! program, pulling in the panic hook and the backtrace printer
//! (`.claude/roadmap/perf.md` §6.9).
//!
//! [`path`] is the conversion seam, [`abi`] the seven entry points and their
//! return contracts, `sys` the platform calls — **and nowhere else**, the
//! shape [`crate::os_time`] and [`crate::os_env`] already follow so
//! `check_platform_cross.sh` can hold the line.
//!
//! Entry: a NUL-terminated `i8*` path, or a caller-owned out-buffer and its
//! capacity. Exit: every entry point is **total** and none allocates; a
//! failure is a sentinel in the return value, never a panic, which at a C-ABI
//! boundary would be undefined behaviour (CONV-023).

/// Deepest directory nesting the recursive remove descends. The walk
/// recurses, so an unbounded tree would be an unbounded stack; past the bound
/// the removal reports failure. No link is ever followed (see
/// [`abi::axle_rt_remove_recursive`]), so the depth met is one that exists on
/// disk.
pub(crate) const MAX_REMOVE_DEPTH: u32 = 64;

/// What exists at a path. `Other` — a socket, a device, a link seen without
/// following it — collapses onto `Missing` at the ABI, which is
/// `axle_rt_path_kind`'s existing contract and what the Axle side's
/// `PathKind` mirrors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Nothing there, or the platform refused to say.
    Missing,
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// Something that is neither, and that this ABI reports as `Missing`.
    Other,
}

impl Kind {
    /// The `0 / 1 / 2` code `axle_rt_path_kind` returns.
    pub(crate) fn code(self) -> i32 {
        match self {
            Kind::Missing | Kind::Other => 0,
            Kind::File => 1,
            Kind::Directory => 2,
        }
    }
}

/// The `extern "C"` surface itself — every `axle_rt_*` entry point the
/// stdlib's `.axle` filesystem calls bind to. Public because the linker
/// resolves those names against this crate's staticlib; everything the
/// entry points are built on stays private to this module.
pub mod abi;
mod path;

#[cfg(unix)]
#[path = "sys_unix.rs"]
mod sys;

#[cfg(windows)]
#[path = "sys_windows/mod.rs"]
mod sys;

#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime::fs_shims has no filesystem calls for this target — widen \
     the `sys` blocks in this module, the way `os_thread` names its own seam."
);
