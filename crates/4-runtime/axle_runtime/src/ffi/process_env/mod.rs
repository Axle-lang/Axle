//! The process environment, as the *language* exposes it — arbitrary names,
//! arbitrary values, a reader and a writer.
//!
//! This is the second environment seam in the crate and the split is
//! deliberate. [`crate::os_env`] answers the runtime's **own** tuning knobs: a
//! handful of ASCII names it declares itself, read before this process has a
//! second thread and never again, into a bounded stack buffer. Its contract is
//! what makes it sound with no lock at all, and
//! [`check_env_read_is_primed.sh`](../../../../../../tools/watchdogs/check_env_read_is_primed.sh)
//! holds that contract by naming its three call sites. `std/sys/process`'s
//! `getEnv` / `setEnv` fit none of it — the name is the user's, the value is
//! unbounded, the call happens whenever the program says so — and routing them
//! through `os_env` would not widen that seam, it would void the precondition
//! the gate exists to keep.
//!
//! Both exist for the same reason: `std::env::var` / `set_var` are `std` entry
//! points, and an undefined `std` symbol in the object carrying a compiled
//! program's stdlib is a **link edge** the linker follows into `std`'s panic
//! hook, backtrace reader and symbol demangler — in every binary, reached or
//! not.
//!
//! Entry: any `&str` name, and for a write any `&str` value; a name containing
//! a NUL byte is refused rather than truncated at it. Exit: reads are
//! **total** and answer `Option`; writes answer `Result` and change nothing on
//! the refusing path. Neither panics — this is reached from `extern "C"` entry
//! points, where an unwind is undefined behaviour (CONV-023).
//!
//! **The platform lives in the `sys` blocks at the bottom** and nowhere else,
//! the shape [`crate::os_thread`], [`crate::os_time`] and [`crate::os_env`]
//! already follow, so `check_platform_cross.sh` can hold the line.
//!
//! # What makes an unlocked read sound: the write latch, not a mutex
//!
//! `getenv` hands back a pointer *into* the environment table, and
//! `setenv` / `putenv` / `unsetenv` free the string they replace and may
//! reallocate the table itself. Neither side takes a lock a reader could join —
//! `std::env::set_var` is `unsafe` on POSIX for exactly this, and serialises
//! only against std's own writers. A read racing a write is a use-after-free,
//! and a silent one: the bytes are usually still there.
//!
//! Three answers to that were available, and the one taken is the third.
//!
//! - **A mutex around this module.** It would serialise this crate's readers
//!   against this crate's writer and nothing else, at the cost of a lock on
//!   every lookup — and it would still leave a `setenv` from linked C code
//!   unguarded, which is the hazard it would appear to have closed.
//! - **A snapshot taken at startup.** It removes the race by answering from a
//!   copy, and pays for it by *diverging* from the OS: a variable a linked
//!   library sets would be invisible, which is a new wrong answer in place of a
//!   rare crash. It also still needs a lock, for the overlay a writer updates.
//! - **Refusing the write once a second thread exists** — what this module
//!   does. [`set`] and [`unset`] answer [`WriteRefused::ThreadsExist`] once
//!   [`crate::thread::threads_spawned`] reports a thread was created, so the
//!   only writer the language offers cannot run concurrently with any reader.
//!   The window in which writes are allowed is single-threaded by construction,
//!   which is the same property `os_env` obtains by priming, stated as a
//!   refusal instead of as a call-site rule.
//!
//! **Which way that runs.** It is conservative against *this language's* reader
//! racing *this language's* writer, and it closes that completely rather than
//! narrowing it. It does **not** protect against a `setenv` issued by foreign C
//! code on another thread: nothing in this process could, short of not reading
//! the environment at all. What it forfeits is the ability to set a variable
//! after spawning — a program that needs one passes it through its own state,
//! and the refusal says so instead of corrupting a reader.

pub mod abi;

use crate::thread::threads_spawned;

/// Why a write to the environment was refused. No variant is a failure of the
/// platform: each is this module declining before it reaches one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteRefused {
    /// A thread has been created, so the single-threaded window in which a
    /// write cannot race a reader has closed. See the module header.
    ThreadsExist,
    /// The name or the value contains a NUL byte, which no platform can carry:
    /// the C entry point would silently stop at it and set a *different*
    /// variable, or set it to a *different* value.
    EmbeddedNul,
}

/// The value of `name`, or `None`.
///
/// `None` covers the variable being unset, its value not being valid UTF-8,
/// and `name` itself being unrepresentable — the three cases a caller treats
/// alike, because each leaves it with no value and no way to ask again for a
/// better one. Callers that must tell "unset" from "set to empty" use
/// [`is_set`], which is exact on both platforms.
pub fn get(name: &str) -> Option<String> {
    sys::get(name)
}

/// `true` when `name` is set in this process's environment, whatever its
/// value — including the empty string, and including a value this module's
/// [`get`] would decline to render.
pub fn is_set(name: &str) -> bool {
    sys::is_set(name)
}

/// Set `name` to `value`, replacing any existing value.
///
/// Refused once a thread has been created; see the module header for why that
/// is the seam's soundness argument rather than a limitation of the platform.
pub fn set(name: &str, value: &str) -> Result<(), WriteRefused> {
    guard_write(name)?;
    if value.as_bytes().contains(&0) {
        return Err(WriteRefused::EmbeddedNul);
    }
    sys::set(name, value);
    Ok(())
}

/// Remove `name` from this process's environment. Removing a variable that was
/// never set succeeds — the postcondition is "not set", and it already held.
///
/// Refused once a thread has been created, for the same reason as [`set`].
pub fn unset(name: &str) -> Result<(), WriteRefused> {
    guard_write(name)?;
    sys::unset(name);
    Ok(())
}

/// The two refusals every write shares, checked before the platform is
/// reached so a rejected call has changed nothing.
///
/// Order matters: the latch is tested first, so a program that violates the
/// threading contract is told about *that* rather than about a name it could
/// have fixed and still been refused for.
fn guard_write(name: &str) -> Result<(), WriteRefused> {
    if threads_spawned() {
        return Err(WriteRefused::ThreadsExist);
    }
    if name.as_bytes().contains(&0) {
        return Err(WriteRefused::EmbeddedNul);
    }
    Ok(())
}

#[cfg(unix)]
mod sys {
    use core::ffi::c_char;

    /// `name` as libc wants it: its bytes, NUL-terminated.
    ///
    /// Allocating rather than bounded on the stack, and that is the difference
    /// from [`crate::os_env`]: the name here is the user program's and has no
    /// length this runtime may impose on it.
    fn terminated(text: &str) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(text.len() + 1);
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(0);
        bytes
    }

    /// The pointer libc hands back for `name`, or null when it is unset.
    ///
    /// Borrowed, not owned: it points into the environment table and stays
    /// valid until something rewrites that variable. Every caller here copies
    /// out of it before returning, and the module header states why nothing can
    /// rewrite it while they do.
    fn query(name: &str) -> *const c_char {
        if name.as_bytes().contains(&0) {
            return core::ptr::null();
        }
        let key = terminated(name);
        // SAFETY: `key` is NUL-terminated by construction and outlives the
        // call, and `getenv` only reads through it.
        unsafe { libc::getenv(key.as_ptr().cast::<c_char>()) }
    }

    pub(super) fn get(name: &str) -> Option<String> {
        let value = query(name);
        if value.is_null() {
            return None;
        }
        // SAFETY: `value` is a non-null pointer to a NUL-terminated string
        // owned by the process environment, live for this read.
        let bytes = unsafe { core::ffi::CStr::from_ptr(value) }.to_bytes();
        core::str::from_utf8(bytes).ok().map(str::to_owned)
    }

    pub(super) fn is_set(name: &str) -> bool {
        !query(name).is_null()
    }

    pub(super) fn set(name: &str, value: &str) {
        let key = terminated(name);
        let val = terminated(value);
        // A failed `setenv` — only ENOMEM or a malformed name reaches it, and
        // the caller has already excluded the latter — leaves the variable as
        // it was. There is no channel to report it on that the caller could
        // act differently for, and the postcondition it fails is the same one
        // a refusal states.
        // SAFETY: both buffers are NUL-terminated and outlive the call, and
        // the module header establishes that no other thread exists to read
        // the table while this rewrites it.
        unsafe {
            libc::setenv(
                key.as_ptr().cast::<c_char>(),
                val.as_ptr().cast::<c_char>(),
                1,
            );
        }
    }

    pub(super) fn unset(name: &str) {
        let key = terminated(name);
        // SAFETY: as for `set` — a NUL-terminated name, and no concurrent
        // reader by the latch the caller checked.
        unsafe {
            libc::unsetenv(key.as_ptr().cast::<c_char>());
        }
    }
}

#[cfg(windows)]
mod sys {
    /// `GetEnvironmentVariableW` returns `0` both for an unset variable and for
    /// one set to the empty string; only the last-error code separates them.
    const ERROR_ENVVAR_NOT_FOUND: u32 = 203;

    // Declared here rather than taken from `windows-sys`, for the reason
    // `os_env`'s block gives: a four-call surface is not worth a dependency
    // whose own crate graph the linker must then walk.
    extern "system" {
        fn GetEnvironmentVariableW(name: *const u16, out: *mut u16, size: u32) -> u32;
        fn SetEnvironmentVariableW(name: *const u16, value: *const u16) -> i32;
        fn GetLastError() -> u32;
        fn SetLastError(code: u32);
    }

    /// `text` as the **W** entry points want it: UTF-16, NUL-terminated.
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(core::iter::once(0)).collect()
    }

    /// Ask for `name`'s value into `out`, answering what the call returned:
    /// the length written, `0` for unset-or-empty, or a size larger than `out`
    /// when it did not fit.
    ///
    /// The **W** entry point and not `getenv`: the C runtime keeps its own copy
    /// of the environment, taken at startup and updated only through `_putenv`,
    /// so a variable set through the Win32 API after the process began — which
    /// is what [`set`] does — is invisible to it. Reading the process
    /// environment block is reading the same table the setter wrote.
    fn query(name: &[u16], out: &mut [u16]) -> u32 {
        // Clamped **down**, not up: `size` is what the call is told it may
        // write, so a fallback of `u32::MAX` would license a write past `out`.
        // Zero makes it a pure sizing query that writes nothing.
        let size = u32::try_from(out.len()).unwrap_or(0);
        // SAFETY: `name` is NUL-terminated by `wide`, and `out`/`size` describe
        // a live buffer the call writes at most `size` units of.
        unsafe { GetEnvironmentVariableW(name.as_ptr(), out.as_mut_ptr(), size) }
    }

    /// A value this size or shorter is read in one call; a longer one costs a
    /// second, sized exactly. A stack-buffer capacity, not a limit on what a
    /// value may be — nothing is refused for exceeding it.
    const PROBE_UNITS: usize = 512;

    pub(super) fn get(name: &str) -> Option<String> {
        let key = wide(name);
        let mut probe = [0u16; PROBE_UNITS];
        let written = query(&key, &mut probe) as usize;
        if written == 0 {
            // Unset, or set to the empty string — which reads back as an empty
            // value, not as a missing one.
            return if is_set(name) {
                Some(String::new())
            } else {
                None
            };
        }
        if written < probe.len() {
            return String::from_utf16(probe.get(..written)?).ok();
        }
        // It did not fit: the call reported the size it needs, terminator
        // included, so the retry is exact rather than a doubling loop.
        let mut grown = vec![0u16; written];
        let written = query(&key, &mut grown) as usize;
        if written == 0 || written >= grown.len() {
            return None;
        }
        String::from_utf16(grown.get(..written)?).ok()
    }

    pub(super) fn is_set(name: &str) -> bool {
        // Cleared first, so what is read after the query is that query's own
        // verdict: nothing obliges a Win32 call to set the last-error code on a
        // path it considers successful, and a stale `ERROR_ENVVAR_NOT_FOUND`
        // would make an empty value read as absent.
        // SAFETY: a scalar-argument call with no failure mode, touching only
        // this thread's last-error slot.
        unsafe { SetLastError(0) };
        let key = wide(name);
        let mut probe = [0u16; 1];
        if query(&key, &mut probe) != 0 {
            return true;
        }
        // SAFETY: a scalar-returning call with no arguments and no failure mode.
        unsafe { GetLastError() != ERROR_ENVVAR_NOT_FOUND }
    }

    pub(super) fn set(name: &str, value: &str) {
        let key = wide(name);
        let val = wide(value);
        // A refused write leaves the variable as it was, and there is no
        // channel to report it on — the same reading as the unix arm's.
        // SAFETY: both buffers are NUL-terminated and outlive the call.
        unsafe {
            SetEnvironmentVariableW(key.as_ptr(), val.as_ptr());
        }
    }

    pub(super) fn unset(name: &str) {
        let key = wide(name);
        // A null value is how this entry point spells removal.
        // SAFETY: `key` is NUL-terminated and outlives the call; a null value
        // pointer is the documented deletion request, not a dereference.
        unsafe {
            SetEnvironmentVariableW(key.as_ptr(), core::ptr::null());
        }
    }
}

#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime::process_env has no environment access for this target — \
     widen the `sys` blocks in this module, the way `os_thread` names its own \
     seam."
);

#[cfg(test)]
mod tests {
    use super::*;

    /// Names are prefixed so a parallel test binary cannot collide with an
    /// ordinary variable, and each test removes what it set.
    const NAME: &str = "AXLE_PROCESS_ENV_TEST_ROUND_TRIP";

    /// A value written through this seam reads back through it, and is gone
    /// after the removal.
    #[test]
    fn test_set_then_get_round_trips_and_unset_clears() {
        let _single = crate::spawn_latch::test_override::force(false);
        assert_eq!(set(NAME, "vertical"), Ok(()));
        assert!(is_set(NAME));
        assert_eq!(get(NAME).as_deref(), Some("vertical"));
        assert_eq!(unset(NAME), Ok(()));
        assert!(!is_set(NAME));
        assert_eq!(get(NAME), None);
    }

    /// An empty value is *set*, and reads back as the empty string. The two are
    /// separate answers: a flag variable exported with no value must still
    /// count as present, which on Windows only the last-error check tells apart.
    #[test]
    fn test_empty_value_is_present_and_reads_as_empty() {
        let _single = crate::spawn_latch::test_override::force(false);
        const EMPTY: &str = "AXLE_PROCESS_ENV_TEST_EMPTY";
        assert_eq!(set(EMPTY, ""), Ok(()));
        assert!(is_set(EMPTY), "a variable set to the empty string is set");
        assert_eq!(get(EMPTY).as_deref(), Some(""));
        assert_eq!(unset(EMPTY), Ok(()));
    }

    /// A value longer than the fast-path probe is returned whole. The bound is
    /// a buffer capacity, not a limit on what a variable may hold, and a value
    /// silently cut at it would parse as a different, shorter one.
    #[test]
    fn test_value_longer_than_the_probe_is_returned_whole() {
        let _single = crate::spawn_latch::test_override::force(false);
        const LONG: &str = "AXLE_PROCESS_ENV_TEST_LONG";
        let value = "9".repeat(4096);
        assert_eq!(set(LONG, &value), Ok(()));
        assert_eq!(get(LONG).as_deref(), Some(value.as_str()));
        assert_eq!(unset(LONG), Ok(()));
    }

    /// A variable nothing set reads as absent on both queries.
    #[test]
    fn test_lookup_of_an_unset_variable_reports_absent() {
        const UNSET: &str = "AXLE_PROCESS_ENV_TEST_DEFINITELY_UNSET";
        assert!(!is_set(UNSET));
        assert_eq!(get(UNSET), None);
    }

    /// A NUL inside a name or a value is refused rather than silently cutting
    /// the string at it — which would write a *different* variable.
    #[test]
    fn test_embedded_nul_is_refused_on_both_sides() {
        let _single = crate::spawn_latch::test_override::force(false);
        assert_eq!(set("AXLE\0SPLIT", "x"), Err(WriteRefused::EmbeddedNul));
        assert_eq!(set(NAME, "va\0lue"), Err(WriteRefused::EmbeddedNul));
        assert_eq!(unset("AXLE\0SPLIT"), Err(WriteRefused::EmbeddedNul));
        assert!(!is_set("AXLE\0SPLIT"), "the refused name must not exist");
    }

    /// The seam's whole soundness argument: once a thread has been created the
    /// write is refused, so no reader can be holding a pointer the write frees.
    #[test]
    fn test_write_is_refused_once_a_thread_exists() {
        const GUARDED: &str = "AXLE_PROCESS_ENV_TEST_LATCHED";
        let _forced = crate::spawn_latch::test_override::force(true);
        assert_eq!(set(GUARDED, "x"), Err(WriteRefused::ThreadsExist));
        assert_eq!(unset(GUARDED), Err(WriteRefused::ThreadsExist));
        assert!(
            !is_set(GUARDED),
            "a refused write must have changed nothing"
        );
    }
}
