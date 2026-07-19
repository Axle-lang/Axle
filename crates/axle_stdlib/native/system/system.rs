//! `std/system` — runtime constants & primitives FFI exports.
//!
//! Pairs with `axle/system.axle`. Every fn here is a top-level
//! `#[axle_native]` matching the `__axle_stdlib_system_<name>`
//! mangling. The prelude exposes `now`, `exit`, `sleep` as bare
//! free functions to user code; the rest are `System.*` lookups
//! once the user has imported the module via `use std::system`.

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::OnceLock;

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
/// Windows. Matches `System.lineSeparator()`.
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
/// `std/process::exit` for Node-style users.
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

// ─── OS version & GC hook ───────────────────────────────────

/// Best-effort host OS version string. Exact format varies; treat
/// the result as opaque to a contains / starts_with check.
#[axle_native]
fn __axle_stdlib_system_osVersion() -> AxleString {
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
fn __axle_stdlib_system_gc() {
    // intentionally empty
}

// ─── In-process properties (k/v table, separate from env) ──

fn properties() -> &'static Mutex<HashMap<String, String>> {
    static P: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

#[axle_native]
fn __axle_stdlib_system_getProperty(key: AxleString) -> AxleString {
    let v = properties()
        .lock()
        .get(key.as_str())
        .cloned()
        .unwrap_or_default();
    AxleString::from_rust(v)
}

#[axle_native]
fn __axle_stdlib_system_hasProperty(key: AxleString) -> bool {
    properties().lock().contains_key(key.as_str())
}

#[axle_native]
fn __axle_stdlib_system_setProperty(key: AxleString, value: AxleString) {
    properties()
        .lock()
        .insert(key.as_str().to_string(), value.as_str().to_string());
}

// ─── System static-utility class — conventional facade ────────

#[axle_native]
fn __axle_stdlib_system_System_new() -> i64 {
    0
}

#[axle_native]
fn __axle_stdlib_system_System_now(_self: i64) -> i64 {
    __axle_stdlib_system_now()
}

#[axle_native]
fn __axle_stdlib_system_System_nanoTime(_self: i64) -> i64 {
    __axle_stdlib_system_nanoTime()
}

#[axle_native]
fn __axle_stdlib_system_System_osName(_self: i64) -> AxleString {
    __axle_stdlib_system_osName()
}

#[axle_native]
fn __axle_stdlib_system_System_osArch(_self: i64) -> AxleString {
    __axle_stdlib_system_osArch()
}

#[axle_native]
fn __axle_stdlib_system_System_osVersion(_self: i64) -> AxleString {
    __axle_stdlib_system_osVersion()
}

#[axle_native]
fn __axle_stdlib_system_System_lineSeparator(_self: i64) -> AxleString {
    __axle_stdlib_system_lineSeparator()
}

#[axle_native]
fn __axle_stdlib_system_System_fileSeparator(_self: i64) -> AxleString {
    __axle_stdlib_system_fileSeparator()
}

#[axle_native]
fn __axle_stdlib_system_System_pathSeparator(_self: i64) -> AxleString {
    __axle_stdlib_system_pathSeparator()
}

#[axle_native]
fn __axle_stdlib_system_System_exit(_self: i64, code: i32) {
    __axle_stdlib_system_exit(code);
}

#[axle_native]
fn __axle_stdlib_system_System_sleep(_self: i64, ms: i64) {
    __axle_stdlib_system_sleep(ms);
}

#[axle_native]
fn __axle_stdlib_system_System_gc(_self: i64) {
    __axle_stdlib_system_gc();
}

#[axle_native]
fn __axle_stdlib_system_System_getProperty(_self: i64, key: AxleString) -> AxleString {
    __axle_stdlib_system_getProperty(key)
}

#[axle_native]
fn __axle_stdlib_system_System_hasProperty(_self: i64, key: AxleString) -> bool {
    __axle_stdlib_system_hasProperty(key)
}

#[axle_native]
fn __axle_stdlib_system_System_setProperty(_self: i64, key: AxleString, value: AxleString) {
    __axle_stdlib_system_setProperty(key, value);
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
