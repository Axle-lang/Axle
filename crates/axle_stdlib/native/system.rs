//! `std/system` — runtime constants & primitives FFI exports.
//!
//! Pairs with `axle/system.axle`. Every fn here is a top-level
//! `#[axle_native]` matching the `__axle_stdlib_system_<name>`
//! mangling. The prelude exposes `now`, `exit`, `sleep` as bare
//! free functions to user code; the rest are `System.*` lookups
//! once the user has imported the module via `use std::system`.

use crate::native::marshal::AxleString;
use axle_stdlib_macros::axle_native;

// ─── Clocks ─────────────────────────────────────────────

/// Wall-clock time in milliseconds since the Unix epoch.
///
/// Maps to `std/system::now() : i64`. Subject to the host
/// clock's resolution (≈ 1ms on Linux/macOS, ≈ 16ms on default
/// Windows timers).
#[axle_native]
fn __axle_stdlib_system_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Monotonic counter in nanoseconds. Absolute value is opaque;
/// use it to time deltas across calls. Anchored to an
/// arbitrary process-start instant so it never goes backwards.
#[axle_native]
fn __axle_stdlib_system_nanoTime() -> i64 {
    use std::sync::OnceLock;
    static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
    let epoch = *EPOCH.get_or_init(std::time::Instant::now);
    let elapsed = std::time::Instant::now().saturating_duration_since(epoch);
    elapsed.as_nanos().min(i64::MAX as u128) as i64
}

// ─── OS / arch info ─────────────────────────────────────

/// Display name of the host OS — `"Windows"`, `"Linux"`,
/// `"macOS"`. Falls back to Rust's raw `OS` string for less
/// common platforms.
#[axle_native]
fn __axle_stdlib_system_osName() -> AxleString {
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
fn __axle_stdlib_system_osArch() -> AxleString {
    AxleString::from_rust(std::env::consts::ARCH.to_string())
}

/// Platform line terminator: `"\n"` on Unix-like, `"\r\n"` on
/// Windows. Matches Java's `System.lineSeparator()`.
#[axle_native]
fn __axle_stdlib_system_lineSeparator() -> AxleString {
    let sep = if cfg!(windows) { "\r\n" } else { "\n" };
    AxleString::from_rust(sep.to_string())
}

/// Path component separator: `"/"` on Unix-like, `"\\"` on
/// Windows.
#[axle_native]
fn __axle_stdlib_system_fileSeparator() -> AxleString {
    let sep = if cfg!(windows) { "\\" } else { "/" };
    AxleString::from_rust(sep.to_string())
}

/// `PATH`-style entry separator: `":"` on Unix-like, `";"` on
/// Windows.
#[axle_native]
fn __axle_stdlib_system_pathSeparator() -> AxleString {
    let sep = if cfg!(windows) { ";" } else { ":" };
    AxleString::from_rust(sep.to_string())
}

// ─── Process lifecycle ──────────────────────────────────

/// Terminate the process with the given exit code.
///
/// Maps to `std/system::exit(code : i32) : void`. Aliased by
/// `std/process::processExit` for Node-style users.
#[axle_native]
fn __axle_stdlib_system_exit(code: i32) {
    std::process::exit(code);
}

/// Block the current thread for `ms` milliseconds. Negative or
/// zero is a no-op so user code doesn't have to guard against
/// `Duration::from_millis` panicking on negatives.
#[axle_native]
fn __axle_stdlib_system_sleep(ms: i64) {
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms as u64));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_zero_returns_immediately() {
        // Non-positive durations must be a no-op so negative user
        // arguments don't panic inside `Duration::from_millis`.
        __axle_stdlib_system_sleep(0);
        __axle_stdlib_system_sleep(-5);
    }

    #[test]
    fn now_is_monotonic_across_two_calls() {
        let a = __axle_stdlib_system_now();
        let b = __axle_stdlib_system_now();
        assert!(b >= a);
    }

    #[test]
    fn nano_time_is_monotonic() {
        let a = __axle_stdlib_system_nanoTime();
        let b = __axle_stdlib_system_nanoTime();
        assert!(b >= a, "nanoTime regressed: {} -> {}", a, b);
    }

    #[test]
    fn os_name_is_known() {
        let s = __axle_stdlib_system_osName();
        let v = s.as_str();
        assert!(
            matches!(v, "Windows" | "Linux" | "macOS") || !v.is_empty(),
            "osName returned an unexpected empty/unknown value: {:?}",
            v
        );
    }

    #[test]
    fn separators_are_platform_correct() {
        let line = __axle_stdlib_system_lineSeparator();
        if cfg!(windows) {
            assert_eq!(line.as_str(), "\r\n");
        } else {
            assert_eq!(line.as_str(), "\n");
        }
        let file = __axle_stdlib_system_fileSeparator();
        if cfg!(windows) {
            assert_eq!(file.as_str(), "\\");
        } else {
            assert_eq!(file.as_str(), "/");
        }
        let path = __axle_stdlib_system_pathSeparator();
        if cfg!(windows) {
            assert_eq!(path.as_str(), ";");
        } else {
            assert_eq!(path.as_str(), ":");
        }
    }
}
