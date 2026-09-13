//! The command line this process was started with.
//!
//! `std::env::args` answers the same question and is a `std` entry point: an
//! undefined `std` symbol in the object that carries a compiled program's
//! runtime and stdlib is a **link edge** the linker follows into `std`'s panic
//! hook, backtrace reader and symbol demangler — in every program, whether or
//! not the arguments are ever read. Asking the platform directly ends the
//! chain at `libc` / `kernel32`.
//!
//! Entry: nothing, from any thread, at any point. Exit: [`all`] is **total** —
//! it answers a slice, empty when the platform will not say, and never fails.
//!
//! **The platform lives in the two `sys` seams** and nowhere else, the shape
//! [`crate::os_thread`], [`crate::os_time`] and [`crate::os_env`] already
//! follow, so `check_platform_cross.sh` can hold the line.
//!
//! ## Why the answer is captured once and kept
//!
//! Each seam pays a syscall or a parse to produce the vector, and every caller
//! wants the whole of it — an index-at-a-time surface over a re-read would be
//! quadratic across a program's own argument loop. The captured vector is
//! **leaked** rather than dropped: it lives as long as the process either way,
//! and leaking it is what lets [`all`] hand out a `&'static [String]` instead
//! of a clone per call. One allocation for the life of the program, made at
//! most once.
//!
//! POSIX defines no way to mutate `argv` after start, and Windows hands back
//! the same command line for the life of the process, so a captured answer is
//! observationally the same as a live one.

/// The `extern "C"` surface itself — the two entry points `std/cli` and
/// `std/sys/process` bind to. Public because the linker resolves those names
/// against this crate's staticlib; the capture below stays private.
pub mod abi;

use crate::sync::Mutex;

#[cfg(unix)]
#[path = "sys_unix.rs"]
mod sys;

#[cfg(windows)]
#[path = "sys_windows.rs"]
mod sys;

// A target with neither seam reaches this, and the message names the file to
// add rather than leaving every program with an empty command line and no clue
// why.
#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime::process_args has no command line for this target — add a \
     `sys_*.rs` seam beside the windows and unix ones"
);

/// The captured command line, or `None` until the first call captures it.
///
/// A `Mutex<Option<_>>` on the runtime's own lock rather than a lazily
/// initialised cell: that lock is `const`-constructible, so the `static` needs
/// no first-use gate — and `std`'s gate is precisely one of the edges this
/// module exists to remove.
static ARGS: Mutex<Option<&'static [String]>> = Mutex::new(None);

/// Every argument this process was started with, `argv[0]` first.
///
/// Empty when the platform declines to say — a unix with no `procfs` and no
/// Darwin entry point, or a Windows whose command line came back unparseable.
/// Empty is the honest answer there, and a caller reading `argv[0]` gets
/// `None` from the slice rather than a name this module invented.
pub fn all() -> &'static [String] {
    let mut slot = ARGS.lock();
    slot.get_or_insert_with(|| {
        // Leaked deliberately: see the module header. `Vec::leak` hands back
        // the same allocation, so nothing is copied to obtain the `'static`.
        &*Vec::leak(sys::capture())
    })
}

#[cfg(test)]
mod tests {
    use core::ptr;

    use super::*;

    /// Under `cargo test` the harness binary is started with a real command
    /// line, so this host must answer one — and `argv[0]` must be the binary,
    /// not an empty string a failed capture would leave behind.
    #[test]
    fn test_all_reports_a_non_empty_command_line_under_the_harness() {
        let args = all();
        assert!(!args.is_empty(), "the platform reported no command line");
        let program = args.first().map(String::as_str).unwrap_or_default();
        assert!(!program.is_empty(), "argv[0] is empty");
    }

    /// The capture happens once: two calls see the same allocation, not two
    /// equal copies of it.
    #[test]
    fn test_all_hands_back_the_same_capture_each_time() {
        let first = all();
        let second = all();
        assert!(
            ptr::eq(first, second),
            "the command line was captured twice"
        );
    }
}
