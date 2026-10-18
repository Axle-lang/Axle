//! Environment-variable lookup, from the operating system.
//!
//! The one place the runtime asks the platform for an environment variable, so
//! `std::env`'s link edge (panic hook, backtrace printer, demangler) stays out
//! of every program. The platform lives in the `sys` blocks at the bottom.
//!
//! Entry: an **ASCII** name, a `const` of the reader's module. Exit: both
//! queries are total, never allocate, and are private — a reader reaches them
//! only through a [`Cached`] / [`CachedText`] `static`, so each runs once,
//! before `os_thread::spawn` creates a second thread. `is_set` is exact;
//! `read_ascii` answers `None` for an unset, overlong or non-ASCII value.

use core::str;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::sync::Mutex;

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

/// "Not asked yet" for a [`Cached`] word. Never an answer: a decoded
/// `u64::MAX` is stored one below it.
const UNREAD: u64 = u64::MAX;

/// One scalar answer about the environment, asked once.
///
/// Declared as a `static` by the reader that owns the question, so the cache
/// lives as long as the process and cannot be dropped between calls. A plain
/// atomic rather than a `OnceLock`, for the reason the module header gives:
/// two threads racing the first ask both query a variable no part of this
/// runtime writes and store the same answer.
pub(crate) struct Cached {
    word: AtomicU64,
}

impl Cached {
    /// A cache nothing has filled.
    pub(crate) const fn new() -> Self {
        Self {
            word: AtomicU64::new(UNREAD),
        }
    }

    /// Whether `name` is set, whatever its value, asked once.
    pub(crate) fn is_set(&self, name: &str) -> bool {
        self.fill(|| u64::from(is_set(name))) != 0
    }

    /// `decode` of the value of `name` (`None` when unset, overlong or not
    /// ASCII), asked once. The decoded word saturates one below `u64::MAX`,
    /// which is the "not asked yet" marker.
    pub(crate) fn decoded(&self, name: &str, decode: impl FnOnce(Option<&str>) -> u64) -> u64 {
        self.fill(|| {
            let mut buf = [0u8; MAX_VALUE_BYTES];
            decode(read_ascii(name, &mut buf))
        })
    }

    /// The cached word, or the one query that fills it.
    fn fill(&self, query: impl FnOnce() -> u64) -> u64 {
        let cached = self.word.load(Ordering::Relaxed);
        if cached != UNREAD {
            return cached;
        }
        let answer = query().min(UNREAD - 1);
        self.word.store(answer, Ordering::Relaxed);
        answer
    }

    /// Whether an answer is held, so a test can tell "asked" from "never asked".
    #[cfg(test)]
    pub(crate) fn is_filled(&self) -> bool {
        self.word.load(Ordering::Relaxed) != UNREAD
    }
}

/// One answer about the environment that is a value rather than a word, asked
/// once. Declared as a `static`, like [`Cached`].
///
/// Behind the runtime's own [`Mutex`] and not an atomic because the value does
/// not fit one; the lock is taken by the priming ask and by the reader that
/// consumes the value, never by a query of the environment.
pub(crate) struct CachedText<T> {
    slot: Mutex<Option<T>>,
}

impl<T> CachedText<T> {
    /// A cache nothing has filled.
    pub(crate) const fn new() -> Self {
        Self {
            slot: Mutex::new(None),
        }
    }

    /// Fill the cache from `decode` of the value of `name` (`None` when unset,
    /// overlong or not ASCII), unless an earlier call already did.
    pub(crate) fn fill(&self, name: &str, decode: impl FnOnce(Option<&str>) -> T) {
        let mut slot = self.slot.lock();
        if slot.is_some() {
            return;
        }
        let mut buf = [0u8; MAX_VALUE_BYTES];
        *slot = Some(decode(read_ascii(name, &mut buf)));
    }

    /// Hand `then` the cached value, or `None` while nothing has filled the
    /// cache. Never queries the environment.
    pub(crate) fn with_cached<R>(&self, then: impl FnOnce(Option<&T>) -> R) -> R {
        let slot = self.slot.lock();
        then(slot.as_ref())
    }
}

/// `true` when `name` is set in this process's environment, whatever its
/// value — including the empty string.
fn is_set(name: &str) -> bool {
    with_name(name, sys::is_set).unwrap_or(false)
}

/// The value of `name`, copied into `out`, as a `&str`.
///
/// `None` when the variable is unset, when its value does not fit `out`, or
/// when it is not entirely ASCII — the three cases the module header treats
/// alike.
fn read_ascii<'b>(name: &str, out: &'b mut [u8; MAX_VALUE_BYTES]) -> Option<&'b str> {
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
        // Clamped **down**, not up: `size` is what the call may write, so a
        // `u32::MAX` fallback would license a write past `out`. Zero makes it a
        // sizing query that writes nothing, read as "does not fit".
        let size = u32::try_from(out.len()).unwrap_or(0);
        // SAFETY: `wide` is NUL-terminated (the caller's slice carries the
        // terminator and the buffer is zeroed beyond it), and `out`/`size`
        // describe a live buffer the call writes at most `size` units of.
        unsafe { GetEnvironmentVariableW(wide.as_ptr(), out.as_mut_ptr(), size) }
    }

    pub(super) fn is_set(name: &[u8]) -> bool {
        // Clear the last-error slot first so the query's own verdict is read: a
        // Win32 call need not set it on success, and a stale
        // `ERROR_ENVVAR_NOT_FOUND` would read an empty value as absent.
        // SAFETY: a scalar-argument call with no failure mode, touching only
        // this thread's last-error slot.
        unsafe { SetLastError(0) };
        let mut probe = [0u16; 1];
        if query(name, &mut probe) != 0 {
            return true;
        }
        // Zero means "empty value" or "no such variable"; only the error code
        // tells them apart, and it is read off the call that just ran rather
        // than a per-platform errno slot.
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

    /// The first answer is the only one: a variable changed afterwards is not
    /// asked about again, which is the property that closes the `setenv`
    /// window for every later thread.
    #[test]
    fn test_cached_flag_keeps_its_first_answer_after_the_variable_changes() {
        const NAME: &str = "AXLE_OS_ENV_TEST_CACHED_FLAG";
        let cache = Cached::new();
        env::remove_var(NAME);
        assert!(!cache.is_filled());
        assert!(!cache.is_set(NAME));
        assert!(cache.is_filled());
        env::set_var(NAME, "1");
        assert!(!cache.is_set(NAME), "the cache re-queried the environment");
        env::remove_var(NAME);
    }

    /// The decoder runs on the first ask alone, and a decoded `u64::MAX` is
    /// stored as an answer instead of reading as "not asked yet".
    #[test]
    fn test_cached_decoded_runs_the_decoder_once_and_saturates_the_marker() {
        const NAME: &str = "AXLE_OS_ENV_TEST_CACHED_DECODED";
        let cache = Cached::new();
        env::set_var(NAME, "7");
        let first = cache.decoded(NAME, |raw| raw.and_then(|v| v.parse().ok()).unwrap_or(0));
        assert_eq!(first, 7);
        env::set_var(NAME, "9");
        let second = cache.decoded(NAME, |_| unreachable!("a filled cache must not decode"));
        assert_eq!(second, 7);
        env::remove_var(NAME);

        let maxed = Cached::new();
        assert_eq!(maxed.decoded(NAME, |_| u64::MAX), u64::MAX - 1);
        assert!(maxed.is_filled(), "a saturated answer is still an answer");
    }

    /// A value-shaped answer is decoded once and then only read back.
    #[test]
    fn test_cached_text_fills_once_and_is_read_back_without_a_query() {
        const NAME: &str = "AXLE_OS_ENV_TEST_CACHED_TEXT";
        let cache: CachedText<usize> = CachedText::new();
        assert_eq!(cache.with_cached(|held| held.copied()), None);
        env::set_var(NAME, "abc");
        cache.fill(NAME, |raw| raw.map_or(0, str::len));
        env::set_var(NAME, "abcdef");
        cache.fill(NAME, |_| unreachable!("a filled cache must not decode"));
        assert_eq!(cache.with_cached(|held| held.copied()), Some(3));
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
