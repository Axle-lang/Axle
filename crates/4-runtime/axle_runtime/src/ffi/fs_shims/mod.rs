//! Filesystem shims for `std/io/path` — the operations ISO C stdio cannot
//! express and whose platform names diverge.
//!
//! Built on raw syscalls rather than on `std::fs` / `std::path` /
//! `std::env`: an undefined `std` symbol in the object holding this crate's
//! `extern "C"` entry points is a **link edge** the linker follows in every
//! program, pulling in the panic hook and the backtrace printer.
//!
//! [`path`] is the conversion seam, [`abi`] the entry points and their
//! return contracts, [`tree`] the create-ancestors and no-follow-removal policy
//! they delegate to, `sys` the platform calls — **and nowhere else**, the
//! shape [`crate::os_time`] and [`crate::os_env`] already follow so
//! `check_platform_cross.sh` can hold the line.
//!
//! Entry: a NUL-terminated `i8*` path, or a caller-owned out-buffer and its
//! capacity. Exit: every entry point is **total** and none allocates; a
//! failure is a sentinel in the return value, never a panic, which at a C-ABI
//! boundary would be undefined behaviour.

use core::ffi::c_void;

use axle_common::abi::runtime_ffi_symbol::code;

/// Deepest directory nesting the recursive remove descends. The walk
/// recurses, so an unbounded tree would be an unbounded stack; past the bound
/// the removal reports failure. No link is ever followed (see
/// [`abi::axle_rt_remove_recursive`]), so the depth met is one that exists on
/// disk.
pub(crate) const MAX_REMOVE_DEPTH: u32 = 64;

/// Why a path query answered nothing.
///
/// Three refusals must not reach the program as one `-1`, because they are not
/// fixed the same way: the OS declining is not the caller's problem, a name
/// that is not UTF-8 is the *filesystem's* content (NTFS permits an unpaired
/// surrogate, so this is reachable on a real disk), and a path longer than a
/// buffer is a bound this runtime sets. A caller told only "it failed" cannot
/// tell which of the three it is looking at, and two of them are actionable.
///
/// The values are an **ABI**: they are what `axle_rt_getcwd` and
/// `axle_rt_exe_path` return in place of a length, and the `.axle` surface
/// mirrors them (`std/io/path`). `test_path_refusal_codes_are_the_abi` pins
/// them, so a renumbering breaks a test rather than a program's reading of a
/// negative number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathRefusal {
    /// The platform refused to answer, or reported a length its own
    /// out-buffer could not have held (how these calls report truncation).
    Unavailable,
    /// The path is not representable as UTF-8. Windows only: a unix path is
    /// bytes and needs no rendering, so this cannot arise there.
    ///
    /// It stays in the enum on both platforms because the *codes* are one
    /// ABI: a program reads the same numbers whichever host produced them,
    /// and a variant that existed only under `cfg(windows)` would renumber
    /// the ones after it on unix.
    #[cfg_attr(unix, allow(dead_code, reason = "constructed only on Windows"))]
    NotUtf8,
    /// The path is longer than a path buffer holds. The runtime's bound, not
    /// the platform's.
    TooLong,
    /// The path is longer than the buffer **the caller** supplied. Separate
    /// from `TooLong` because the fix is the caller's: pass a bigger one.
    DoesNotFit,
}

impl PathRefusal {
    /// The negative code the ABI returns in place of a byte length.
    pub(crate) fn code(self) -> i64 {
        match self {
            PathRefusal::Unavailable => code::PATH_UNAVAILABLE,
            PathRefusal::NotUtf8 => code::PATH_NOT_UTF8,
            PathRefusal::TooLong => code::PATH_TOO_LONG,
            PathRefusal::DoesNotFit => code::PATH_DOES_NOT_FIT,
        }
    }
}

/// How a file is opened: the three ISO C mode strings the standard library
/// asks for, named rather than spelled at the seam.
///
/// The mode does not cross the ABI as text. A mode string would be a second
/// buffer to bound and to widen for a handful of values that never vary, and the
/// spelling matters: `"r"` without the `b` translates line endings on Windows,
/// which nobody reading the call site would see. The wire carries a code the
/// Axle side's `FileOpenMode` maps onto (`std/ffi/file`).
///
/// The values are an **ABI**, pinned by `test_open_mode_codes_are_the_abi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenMode {
    /// `"rb"` — read an existing file; refuse a missing one.
    Read,
    /// `"wb"` — create or truncate, then write.
    Write,
    /// `"ab"` — create if missing, then write past the end.
    Append,
    /// `"r+b"` — read and write an existing file at any position; refuse a
    /// missing one, truncate nothing.
    Update,
    /// `"w+b"` — create or truncate, then read and write at any position.
    Recreate,
}

impl OpenMode {
    /// The mode `code` names, or `None` — which the entry point answers as a
    /// refused open rather than picking a mode the caller did not ask for.
    pub(crate) fn from_code(code: i32) -> Option<OpenMode> {
        match code {
            code::OPEN_READ => Some(OpenMode::Read),
            code::OPEN_WRITE => Some(OpenMode::Write),
            code::OPEN_APPEND => Some(OpenMode::Append),
            code::OPEN_UPDATE => Some(OpenMode::Update),
            code::OPEN_RECREATE => Some(OpenMode::Recreate),
            _ => None,
        }
    }
}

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
            Kind::Missing | Kind::Other => code::PATH_IS_ABSENT,
            Kind::File => code::PATH_IS_FILE,
            Kind::Directory => code::PATH_IS_DIRECTORY,
        }
    }
}

/// Whether a read or a write on the open C stream `stream` may wait for
/// somebody else: true for a pipe, a FIFO or a terminal, false for a file.
///
/// A stream whose kind cannot be read answers true: a call that did not need a
/// worker costs a hand-off, one that did would hold its carrier.
pub fn stream_may_wait(stream: *mut c_void) -> bool {
    !stream.is_null() && !sys::is_regular_file(stream)
}

/// The `extern "C"` surface itself — every `axle_rt_*` entry point the
/// stdlib's `.axle` filesystem calls bind to. Public because the linker
/// resolves those names against this crate's staticlib; everything the
/// entry points are built on stays private to this module.
pub mod abi;
mod path;
mod tree;

#[cfg(unix)]
#[path = "sys_unix/mod.rs"]
mod sys;

#[cfg(windows)]
#[path = "sys_windows/mod.rs"]
mod sys;

#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime::fs_shims has no filesystem calls for this target — widen \
     the `sys` blocks in this module, the way `os_thread` names its own seam."
);
