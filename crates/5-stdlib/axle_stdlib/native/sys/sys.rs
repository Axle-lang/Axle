//! `std/sys` — runtime constants & primitives FFI exports.
//!
//! Pairs with `axle/sys/sys.axle`. Every fn here is a top-level
//! `#[axle_native]` matching the `__axle_stdlib_sys_<name>`
//! mangling. The prelude exposes `now`, `exit`, `sleep` as bare
//! free functions to user code; the rest are reached via
//! `use std::sys::<name>;`.

use axle_runtime::marshal::AxleString;
use axle_runtime::os_time::{monotonic_nanos, sleep_millis, wall_clock_millis};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;
use std::collections::HashMap;
use std::sync::OnceLock;

// ─── Clocks ─────────────────────────────────────────────

// The three clock natives are the runtime's `os_time` seen from Axle. That
// module holds the one platform seam for this question — two `sys` blocks
// `check_platform_cross.sh` compiles for both targets — and a second
// implementation here would be a second thing to keep right.

/// Wall-clock time in milliseconds since the Unix epoch.
///
/// Maps to `std/sys::now() : i64`. Subject to the host
/// clock's resolution (≈ 1ms on Linux/macOS, ≈ 16ms on default
/// Windows timers).
#[axle_native]
fn __axle_stdlib_sys_now() -> i64 {
    wall_clock_millis()
}

/// Monotonic counter in nanoseconds. Absolute value is opaque;
/// use it to time deltas across calls. Anchored where the platform
/// anchors it — boot on both — so it never goes backwards.
#[axle_native]
fn __axle_stdlib_sys_nanoTime() -> i64 {
    monotonic_nanos()
}

// ─── OS / arch info ─────────────────────────────────────

/// Display name of the host OS — `"Windows"`, `"Linux"`,
/// `"macOS"`. Falls back to Rust's raw `OS` string for less
/// common platforms.
#[axle_native]
fn __axle_stdlib_sys_osName() -> AxleString {
    let name = match std::env::consts::OS {
        "windows" => "Windows".to_string(),
        "linux" => "Linux".to_string(),
        "macos" => "macOS".to_string(),
        other => other.to_string(),
    };
    AxleString::from_rust(name)
}

/// CPU architecture — `"x86_64"`, `"aarch64"`, `"x86"`, …
#[axle_native]
fn __axle_stdlib_sys_osArch() -> AxleString {
    AxleString::from_rust(std::env::consts::ARCH.to_string())
}

/// Platform line terminator: `"\n"` on Unix-like, `"\r\n"` on
/// Windows.
#[axle_native]
fn __axle_stdlib_sys_lineSeparator() -> AxleString {
    let sep = if cfg!(windows) { "\r\n" } else { "\n" };
    AxleString::from_rust(sep.to_string())
}

/// Path component separator: `"/"` on Unix-like, `"\\"` on
/// Windows.
#[axle_native]
fn __axle_stdlib_sys_fileSeparator() -> AxleString {
    let sep = if cfg!(windows) { "\\" } else { "/" };
    AxleString::from_rust(sep.to_string())
}

/// `PATH`-style entry separator: `":"` on Unix-like, `";"` on
/// Windows.
#[axle_native]
fn __axle_stdlib_sys_pathSeparator() -> AxleString {
    let sep = if cfg!(windows) { ";" } else { ":" };
    AxleString::from_rust(sep.to_string())
}

// ─── Process lifecycle ──────────────────────────────────

/// Terminate the process with the given exit code.
///
/// Maps to `std/sys::exit(code : i32) : void`.
#[axle_native]
fn __axle_stdlib_sys_exit(code: i32) {
    // The runtime's own departure, not `std::process::exit`: a compiled
    // program already leaves through `__axle_exit`, and two spellings of the
    // same stop would be two answers to "what flushes, and in what order".
    // `axle_runtime::halt` states why it is libc's `exit`.
    axle_runtime::ffi::__axle_exit(code)
}

/// Block the current thread for `ms` milliseconds. Negative or
/// zero is a no-op, so a caller's arithmetic slip is not a wait of
/// roughly five hundred million years.
#[axle_native]
fn __axle_stdlib_sys_sleep(ms: i64) {
    sleep_millis(ms);
}

// ─── OS version & GC hook ───────────────────────────────────

/// Best-effort host OS version string. Exact format varies; treat
/// the result as opaque to a contains / starts_with check.
#[axle_native]
fn __axle_stdlib_sys_osVersion() -> AxleString {
    let v = if cfg!(target_os = "windows") {
        // `cmd /c ver` is the cheapest portable way; if it ever
        // fails we fall back to a generic tag rather than throwing.
        std::process::Command::new("cmd")
            .args(["/c", "ver"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| "Windows".to_string())
    } else {
        std::process::Command::new("uname")
            .arg("-r")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| std::env::consts::OS.to_string())
    };
    AxleString::from_rust(v)
}

/// No-op today. Axle has no garbage collector — heap-shared
/// objects use refcounting, and arena objects free on scope exit.
/// The hook is kept so source ported compiles without
/// an `unknown identifier` error; it will gain meaning if/when a
/// generational collector lands.
#[axle_native]
fn __axle_stdlib_sys_gc() {
    // intentionally empty
}

// ─── In-process properties (k/v table, separate from env) ──

fn properties() -> &'static Mutex<HashMap<String, String>> {
    static P: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

#[axle_native]
fn __axle_stdlib_sys_getProperty(key: AxleString) -> AxleString {
    let v = properties()
        .lock()
        .get(key.as_str())
        .cloned()
        .unwrap_or_default();
    AxleString::from_rust(v)
}

#[axle_native]
fn __axle_stdlib_sys_hasProperty(key: AxleString) -> bool {
    properties().lock().contains_key(key.as_str())
}

#[axle_native]
fn __axle_stdlib_sys_setProperty(key: AxleString, value: AxleString) {
    properties()
        .lock()
        .insert(key.as_str().to_string(), value.as_str().to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_zero_returns_immediately() {
        // Non-positive durations must be a no-op so negative user
        // arguments don't panic inside `Duration::from_millis`.
        __axle_stdlib_sys_sleep(0);
        __axle_stdlib_sys_sleep(-5);
    }

    #[test]
    fn now_is_monotonic_across_two_calls() {
        let a = __axle_stdlib_sys_now();
        let b = __axle_stdlib_sys_now();
        assert!(b >= a);
    }

    #[test]
    fn nano_time_is_monotonic() {
        let a = __axle_stdlib_sys_nanoTime();
        let b = __axle_stdlib_sys_nanoTime();
        assert!(b >= a, "nanoTime regressed: {} -> {}", a, b);
    }

    /// The native reads the runtime's monotonic clock, not a second one.
    ///
    /// The discriminator is the **origin**: a clock anchored at process start
    /// and one anchored at boot both count nanoseconds and both run forwards,
    /// so only the distance between two readings taken back to back can tell
    /// them apart — it is the process's uptime, which is orders of magnitude
    /// past this bound by the time a test binary reaches here.
    #[test]
    fn test_nano_time_reads_the_runtime_clock_not_a_second_origin() {
        const CLOSE_ENOUGH_NANOS: i64 = 100_000_000;
        let native = __axle_stdlib_sys_nanoTime();
        let runtime = monotonic_nanos();
        assert!(
            (runtime - native).abs() < CLOSE_ENOUGH_NANOS,
            "nanoTime {native} vs the runtime clock's {runtime}: different origins"
        );
    }

    /// Same question for the wall clock: one implementation, one epoch.
    #[test]
    fn test_now_reads_the_runtime_wall_clock() {
        const CLOSE_ENOUGH_MILLIS: i64 = 100;
        let native = __axle_stdlib_sys_now();
        let runtime = wall_clock_millis();
        assert!(
            (runtime - native).abs() < CLOSE_ENOUGH_MILLIS,
            "now() answered {native} against the runtime clock's {runtime}"
        );
    }

    /// And the sleep actually waits, so the routing above cannot be satisfied
    /// by a shim that returns at once.
    #[test]
    fn test_sleep_waits_at_least_the_requested_time() {
        let before = __axle_stdlib_sys_now();
        __axle_stdlib_sys_sleep(30);
        let waited = __axle_stdlib_sys_now() - before;
        assert!(waited >= 25, "a 30 ms sleep waited {waited} ms");
    }

    #[test]
    fn os_name_is_known() {
        let s = __axle_stdlib_sys_osName();
        let v = s.as_str();
        assert!(
            matches!(v, "Windows" | "Linux" | "macOS") || !v.is_empty(),
            "osName returned an unexpected empty/unknown value: {:?}",
            v
        );
    }

    #[test]
    fn separators_are_platform_correct() {
        let line = __axle_stdlib_sys_lineSeparator();
        if cfg!(windows) {
            assert_eq!(line.as_str(), "\r\n");
        } else {
            assert_eq!(line.as_str(), "\n");
        }
        let file = __axle_stdlib_sys_fileSeparator();
        if cfg!(windows) {
            assert_eq!(file.as_str(), "\\");
        } else {
            assert_eq!(file.as_str(), "/");
        }
        let path = __axle_stdlib_sys_pathSeparator();
        if cfg!(windows) {
            assert_eq!(path.as_str(), ";");
        } else {
            assert_eq!(path.as_str(), ":");
        }
    }
}
