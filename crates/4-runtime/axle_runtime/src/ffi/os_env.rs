//! Environment-variable lookup, from the operating system.
//!
//! `std::env::var` / `var_os` answer the same question and are `std` entry
//! points that reach `panic!` inside their own bodies. What that costs is not
//! the panic — it is the **link edge**: the object holding the runtime's
//! `extern "C"` entry points names them as undefined symbols, so the linker
//! pulls `std`'s codegen unit into every program, and with it the panic hook,
//! the backtrace printer and the symbol demangler. Removing all but the last
//! such edge buys nothing — that one still drags the unit — which is why each
//! of them is worth a seam of its own.
//!
//! One module rather than a lookup per caller: the runtime reads two
//! variables from two unrelated places, and a second copy of this seam is a
//! second place for the platform split to drift (CONV-005/007's reason,
//! applied to a mechanism instead of a constant).
//!
//! **The platform lives in the `sys` blocks at the bottom** and nowhere else,
//! the shape [`crate::os_thread`] and [`crate::os_time`] already follow, so
//! `check_platform_cross.sh` can hold the line.
//!
//! Entry: an **ASCII** variable name — every name this runtime reads is a
//! `const` in its own module, so the restriction is on names that do not
//! exist rather than on a caller's data. Exit: both queries are **total**;
//! neither allocates, and the value lands in a caller-owned buffer.
//!
//! ## When the environment is read, and why only then
//!
//! **Both queries run before this process has a second thread, and never
//! again.** `getenv` and the unix `environ` walk hand back a pointer *into*
//! the environment table; `setenv` / `putenv` / `unsetenv` free the string
//! they replace and may reallocate the table itself. `std::env::set_var`
//! takes an internal lock for exactly that reason, and this seam
//! participates in no lock — nor could it, since the writer is `libc`'s and
//! takes none either. A read racing a write is a use-after-free.
//!
//! So the race is removed rather than guarded: [`crate::os_thread::spawn`]
//! forces both readers to their cached answer before it creates a thread, so
//! every query in the process happens while there is exactly one. Both
//! callers already cache — `AXLE_VERBOSE` in an atomic gate, `AXLE_LLC_BYTES`
//! in the last-level-cache figure — so nothing re-queries afterwards.
//!
//! That is a rule about *call sites*, which is why
//! [`axle_internal_lint` `env-read-is-not-primed`](../../../../../crates/7-dev/axle_internal_lint/src/passes/env_read_is_primed.rs)
//! holds it: a third caller elsewhere in the runtime would read the
//! environment at some unpredictable later point, from whichever thread got
//! there first, and nothing in this module could tell.
//!
//! ## What the two answers mean
//!
//! [`is_set`] is exact on both platforms, including for a variable set to the
//! empty string — it is the presence test a flag variable wants.
//!
//! [`read_ascii`] reports the value only when every byte of it is ASCII, and
//! reports `None` — the same answer as "unset" — otherwise. That collapse is
//! deliberate and it is what keeps the Windows half free of a character-set
//! conversion: the values this serves are a decimal integer and a flag, a
//! non-ASCII one is neither, and both callers already treat an unusable value
//! as absent rather than as an error. It runs conservative against *acting on
//! a value nobody meant*, and forfeits the ability to distinguish a mis-set
//! variable from an unset one — a diagnostic this runtime does not offer for
//! either case.

use core::str;

/// Longest variable name this module will query, NUL included.
///
/// The names are `const`s in this crate; the bound exists so the widened /
/// NUL-terminated copy can live on the stack rather than in an allocation.
const MAX_NAME_BYTES: usize = 64;

/// Longest value this module will report.
///
/// A tuning knob's value, not a data channel: a decimal integer and a flag.
/// Anything longer is reported as absent, for the reason the module header
/// gives.
pub(crate) const MAX_VALUE_BYTES: usize = 256;

/// `true` when `name` is set in this process's environment, whatever its
/// value — including the empty string.
pub(crate) fn is_set(name: &str) -> bool {
    with_name(name, sys::is_set).unwrap_or(false)
}

/// The value of `name`, copied into `out`, as a `&str`.
///
/// `None` when the variable is unset, when its value does not fit `out`, or
/// when it is not entirely ASCII — the three cases the module header treats
/// alike.
pub(crate) fn read_ascii<'b>(name: &str, out: &'b mut [u8; MAX_VALUE_BYTES]) -> Option<&'b str> {
    let len = with_name(name, |n| sys::read_ascii(n, out))??;
    let bytes = out.get(..len)?;
    if !bytes.is_ascii() {
        return None;
    }
    // ASCII is valid UTF-8, so this cannot fail; `?` rather than an
    // `expect` because a total function has no reason to carry a panic.
    str::from_utf8(bytes).ok()
}

/// Run `query` against `name` rendered as the platform wants it — NUL
/// terminated, and ASCII-checked so the Windows widening below is exact.
///
/// `None` when the name is not ASCII or does not fit: neither is a name this
/// crate has, and answering "no such variable" is the honest reading of a
/// name the platform was never asked about.
fn with_name<T>(name: &str, query: impl FnOnce(&[u8]) -> T) -> Option<T> {
    let bytes = name.as_bytes();
    if !bytes.is_ascii() || bytes.len() + 1 > MAX_NAME_BYTES || bytes.contains(&0) {
        return None;
    }
    let mut buf = [0u8; MAX_NAME_BYTES];
    buf.get_mut(..bytes.len())?.copy_from_slice(bytes);
    Some(query(buf.get(..=bytes.len())?))
}

#[cfg(windows)]
mod sys {
    /// `GetEnvironmentVariableW` returns `0` both for an unset variable and
    /// for one set to the empty string; only the last-error code separates
    /// them.
    const ERROR_ENVVAR_NOT_FOUND: u32 = 203;

    // Declared here rather than taken from `windows-sys`, for the reason
    // `os_time`'s block gives: a two-call surface is not worth a dependency
    // whose own crate graph the linker must then walk.
    extern "system" {
        fn GetEnvironmentVariableW(name: *const u16, out: *mut u16, size: u32) -> u32;
        fn GetLastError() -> u32;
        fn SetLastError(code: u32);
    }

    /// The **W** entry point and not `getenv`: the C runtime keeps its own
    /// copy of the environment, taken at startup and updated only through
    /// `_putenv`, so a variable set through the Win32 API after the process
    /// began — which is what every Rust caller does — is invisible to it.
    /// Reading the process environment block is reading the same table the
    /// setter wrote.
    fn query(name: &[u8], out: &mut [u16]) -> u32 {
        let mut wide = [0u16; super::MAX_NAME_BYTES];
        // The caller established `name` is ASCII and NUL-terminated, so
        // widening byte by byte is exact — every ASCII byte is its own
        // UTF-16 code unit, and the terminator widens to one too.
        for (slot, byte) in wide.iter_mut().zip(name.iter()) {
            *slot = u16::from(*byte);
        }
        // Clamped **down**, not up: `size` is what the call is told it may
        // write, so a fallback of `u32::MAX` would license a write past `out`
        // — a buffer overflow standing in for a refusal. Zero makes the call a
        // pure sizing query that writes nothing, which every caller here
        // already reads as "does not fit".
        let size = u32::try_from(out.len()).unwrap_or(0);
        // SAFETY: `wide` is NUL-terminated (the caller's slice carries the
        // terminator and the buffer is zeroed beyond it), and `out`/`size`
        // describe a live buffer the call writes at most `size` units of.
        unsafe { GetEnvironmentVariableW(wide.as_ptr(), out.as_mut_ptr(), size) }
    }

    pub(super) fn is_set(name: &[u8]) -> bool {
        // Cleared first, so what is read after the query is that query's own
        // verdict: nothing obliges a Win32 call to set the last-error code on
        // a path it considers successful, and a stale
        // `ERROR_ENVVAR_NOT_FOUND` would make an empty value read as absent.
        // SAFETY: a scalar-argument call with no failure mode, touching only
        // this thread's last-error slot.
        unsafe { SetLastError(0) };
        let mut probe = [0u16; 1];
        if query(name, &mut probe) != 0 {
            return true;
        }
        // Zero means either "empty value" or "no such variable"; the error
        // code is the only thing that tells them apart, and it is read off
        // the call that just ran rather than out of a per-platform errno
        // slot.
        // SAFETY: a scalar-returning call with no arguments and no failure
        // mode.
        unsafe { GetLastError() != ERROR_ENVVAR_NOT_FOUND }
    }

    pub(super) fn read_ascii(name: &[u8], out: &mut [u8; super::MAX_VALUE_BYTES]) -> Option<usize> {
        let mut wide = [0u16; super::MAX_VALUE_BYTES];
        let written = query(name, &mut wide) as usize;
        if written == 0 {
            // Unset, or set to the empty string — which reads back as the
            // empty value, not as a missing one.
            return if is_set(name) { Some(0) } else { None };
        }
        // A value too long for the buffer reports the size it would need
        // instead of copying: it does not fit, which this module treats as
        // absent.
        if written >= wide.len() {
            return None;
        }
        for (slot, unit) in out.iter_mut().zip(wide.iter().take(written)) {
            // A code unit outside ASCII cannot be narrowed without a
            // character-set conversion; `read_ascii`'s caller rejects the
            // whole value on the byte this leaves behind.
            *slot = u8::try_from(*unit).unwrap_or(u8::MAX);
        }
        Some(written)
    }
}

#[cfg(unix)]
mod sys {
    use std::os::raw::c_char;

    /// The pointer libc hands back for `name`, or null when it is unset.
    ///
    /// Borrowed, not owned: it points into the process environment and stays
    /// valid until something rewrites that variable. Every caller here reads
    /// it out before returning.
    fn query(name: &[u8]) -> *const c_char {
        // SAFETY: `name` is NUL-terminated by the caller, and `getenv` only
        // reads through it.
        unsafe { libc::getenv(name.as_ptr() as *const c_char) }
    }

    pub(super) fn is_set(name: &[u8]) -> bool {
        !query(name).is_null()
    }

    pub(super) fn read_ascii(name: &[u8], out: &mut [u8; super::MAX_VALUE_BYTES]) -> Option<usize> {
        let value = query(name);
        if value.is_null() {
            return None;
        }
        let mut len = 0usize;
        loop {
            if len == out.len() {
                // Longer than this module reports; see the header.
                return None;
            }
            // SAFETY: `value` points at a NUL-terminated string owned by the
            // process environment; the loop stops at the terminator and
            // never reads past `out.len()` bytes before finding one, so the
            // read stays inside the string or inside the guard above.
            let byte = unsafe { *value.add(len) } as u8;
            if byte == 0 {
                return Some(len);
            }
            *out.get_mut(len)? = byte;
            len += 1;
        }
    }
}

#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime::os_env has no environment lookup for this target — widen \
     the `sys` blocks in this module, the way `os_thread` names its own seam."
);

#[cfg(test)]
mod tests {
    use std::env;

    use super::*;

    /// A variable nothing set reads as absent on both queries.
    #[test]
    fn test_lookup_of_an_unset_variable_reports_absent() {
        const NAME: &str = "AXLE_OS_ENV_TEST_DEFINITELY_UNSET";
        let mut buf = [0u8; MAX_VALUE_BYTES];
        assert!(!is_set(NAME));
        assert_eq!(read_ascii(NAME, &mut buf), None);
    }

    /// A variable set through the platform API this runtime does *not* call
    /// is still visible to it.
    ///
    /// The guard is on the Windows half: `getenv` reads the C runtime's
    /// startup copy of the environment, which `SetEnvironmentVariableW` —
    /// what every Rust caller ends up in — does not update. A lookup built
    /// on `getenv` passes every test that sets its variable before the
    /// process starts and fails exactly here.
    #[test]
    fn test_lookup_sees_a_variable_set_after_process_start() {
        const NAME: &str = "AXLE_OS_ENV_TEST_SET_AT_RUNTIME";
        let mut buf = [0u8; MAX_VALUE_BYTES];
        env::set_var(NAME, "4194304");
        assert!(is_set(NAME));
        assert_eq!(read_ascii(NAME, &mut buf), Some("4194304"));
        env::remove_var(NAME);
        assert!(!is_set(NAME));
    }

    /// An empty value is *set*, and reads back as the empty string.
    ///
    /// The two are separate answers: a flag variable exported with no value
    /// must still count as present, which on Windows is the case only the
    /// last-error check distinguishes.
    #[test]
    fn test_empty_value_is_present_and_reads_as_empty() {
        const NAME: &str = "AXLE_OS_ENV_TEST_EMPTY";
        let mut buf = [0u8; MAX_VALUE_BYTES];
        env::set_var(NAME, "");
        assert!(is_set(NAME), "a variable set to the empty string is set");
        assert_eq!(read_ascii(NAME, &mut buf), Some(""));
        env::remove_var(NAME);
    }

    /// A value longer than this module reports is absent, not truncated.
    ///
    /// Truncation is the dangerous direction: a size override cut short
    /// parses as a different, smaller size and would be acted on.
    #[test]
    fn test_overlong_value_reports_absent_rather_than_truncating() {
        const NAME: &str = "AXLE_OS_ENV_TEST_OVERLONG";
        let long = "9".repeat(MAX_VALUE_BYTES + 8);
        let mut buf = [0u8; MAX_VALUE_BYTES];
        env::set_var(NAME, &long);
        assert!(is_set(NAME), "it is set — it is only unreadable");
        assert_eq!(read_ascii(NAME, &mut buf), None);
        env::remove_var(NAME);
    }

    /// A name too long, or not ASCII, answers "no such variable" instead of
    /// querying the platform with a mangled one.
    #[test]
    fn test_unrepresentable_name_reports_absent() {
        let mut buf = [0u8; MAX_VALUE_BYTES];
        let overlong = "A".repeat(MAX_NAME_BYTES + 1);
        assert!(!is_set(&overlong));
        assert_eq!(read_ascii(&overlong, &mut buf), None);
        assert!(!is_set("AXLE_ÉNV"));
        assert_eq!(read_ascii("AXLE_ÉNV", &mut buf), None);
    }
}
