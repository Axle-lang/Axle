//! `std/process` — process state and lifecycle FFI exports.
//!
//! Exposes argv / cwd / env / pid / lifecycle through the same
//! prelude-free-function ABI used by `std/system`. FFI symbols
//! follow `__axle_stdlib_process_<name>`.
//!
//! ## Argv caching
//!
//! `std::env::args()` walks the OS argument vector on every call,
//! and `argAt(i)` would do that walk per index — quadratic over
//! the user's CLI loop. We snapshot once into a `OnceLock<Vec<String>>`
//! so subsequent calls are O(1) lookups. The cost: argv mutations
//! that happen *after* program start are not reflected — but POSIX
//! doesn't define a way to mutate argv anyway, so the cache is
//! observationally indistinguishable from the live call.
//!
//! ## Env mutation contract
//!
//! `setEnv` / `unsetEnv` go through `std::env::set_var` /
//! `std::env::remove_var`. These are technically `unsafe` on
//! POSIX from Rust 1.83+ when the program has spawned threads,
//! because `getenv` is not thread-safe across mutations on glibc.
//! Axle programs that mutate env *should* do so before spawning
//! workers — the runtime doesn't enforce it but documents it
//! here.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use crate::native::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use std::sync::OnceLock;

// ─── Argv cache ────────────────────────────────────────────

fn cached_args() -> &'static [String] {
    static CACHE: OnceLock<Vec<String>> = OnceLock::new();
    CACHE.get_or_init(|| std::env::args().collect())
}

// ─── Working directory ────────────────────────────────────

/// Absolute path to the current working directory.
///
/// On error (rare — the cwd was deleted out from under the
/// process), returns an empty string rather than panicking.
/// Surfacing the IO error via `throws` would force every call
/// site to wrap a try/catch around a primitive that almost never
/// fails in practice.
#[axle_native]
fn __axle_stdlib_process_cwd() -> AxleString {
    let path = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    AxleString::from_rust(path)
}

/// Change the working directory. Throws `IOException` on
/// permission denied / non-existent path.
#[axle_native]
fn __axle_stdlib_process_chdir(path: AxleString, err: *mut AxleException) -> bool {
    match std::env::set_current_dir(path.as_str()) {
        Ok(()) => false,
        Err(e) => {
            // SAFETY: `err` is a valid out-pointer per the FFI
            // contract for `throws` natives.
            unsafe {
                *err =
                    AxleException::io_exception(&format!("chdir({}) failed: {}", path.as_str(), e));
            }
            true
        }
    }
}

// ─── Command-line arguments ──────────────────────────────

#[axle_native]
fn __axle_stdlib_process_argc() -> i32 {
    cached_args().len().min(i32::MAX as usize) as i32
}

/// `argv[index]` with bounds check. Throws
/// `IndexOutOfBoundsException` when `index < 0 || index >= argc`.
#[axle_native]
fn __axle_stdlib_process_argAt(index: i32, out: *mut AxleString, err: *mut AxleException) -> bool {
    let args = cached_args();
    if index < 0 || (index as usize) >= args.len() {
        unsafe {
            *err = AxleException {
                kind: AxleString::from_rust("std/lang::IndexOutOfBoundsException".to_string()),
                message: AxleString::from_rust(format!(
                    "argAt({}) out of bounds — argc is {}",
                    index,
                    args.len()
                )),
                trace_handle: 0,
            };
        }
        return true;
    }
    unsafe {
        *out = AxleString::from_rust(args[index as usize].clone());
    }
    false
}

#[axle_native]
fn __axle_stdlib_process_programName() -> AxleString {
    let args = cached_args();
    let name = args.first().cloned().unwrap_or_default();
    AxleString::from_rust(name)
}

// ─── Environment variables ──────────────────────────────

/// Looks up `key`. Returns the empty string when the variable
/// is unset — pair with `hasEnv` for the unambiguous check.
#[axle_native]
fn __axle_stdlib_process_getEnv(key: AxleString) -> AxleString {
    let value = std::env::var(key.as_str()).unwrap_or_default();
    AxleString::from_rust(value)
}

#[axle_native]
fn __axle_stdlib_process_hasEnv(key: AxleString) -> bool {
    std::env::var(key.as_str()).is_ok()
}

#[axle_native]
fn __axle_stdlib_process_setEnv(key: AxleString, value: AxleString) {
    // SAFETY: see module-level doc comment — env mutation is
    // process-wide and should happen before threads spawn.
    unsafe {
        std::env::set_var(key.as_str(), value.as_str());
    }
}

#[axle_native]
fn __axle_stdlib_process_unsetEnv(key: AxleString) {
    // SAFETY: same caveat as `setEnv` — single-threaded mutation
    // is the safe contract on glibc.
    unsafe {
        std::env::remove_var(key.as_str());
    }
}

// ─── Process identity ────────────────────────────────────

#[axle_native]
fn __axle_stdlib_process_pid() -> i64 {
    std::process::id() as i64
}

#[axle_native]
fn __axle_stdlib_process_parentPid() -> i64 {
    // No portable parent-pid in std. Use libc on Unix and
    // GetCurrentProcessId-walking on Windows when needed.
    // For now expose 0 as "unknown" — refining this needs a
    // platform-specific cfg block.
    #[cfg(unix)]
    {
        // SAFETY: getppid() is always safe.
        unsafe { libc_getppid() as i64 }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

#[cfg(unix)]
extern "C" {
    #[link_name = "getppid"]
    fn libc_getppid() -> i32;
}

// ─── Lifecycle ───────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_process_processExit(code: i32) {
    std::process::exit(code);
}

#[axle_native]
fn __axle_stdlib_process_processAbort() {
    std::process::abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argc_at_least_one() {
        // The test harness always has argv[0] (the test binary).
        let n = __axle_stdlib_process_argc();
        assert!(n >= 1, "argc was {}", n);
    }

    #[test]
    fn cached_args_is_stable_across_calls() {
        let a: Vec<String> = cached_args().to_vec();
        let b: Vec<String> = cached_args().to_vec();
        assert_eq!(a, b);
    }

    #[test]
    fn cwd_is_non_empty() {
        let s = __axle_stdlib_process_cwd();
        assert!(!s.as_str().is_empty(), "cwd returned an empty string");
    }

    #[test]
    fn pid_is_positive() {
        assert!(__axle_stdlib_process_pid() > 0);
    }

    #[test]
    fn env_round_trip() {
        let key = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        let value = AxleString::from_rust("hello".to_string());
        // Initially absent.
        let key_view = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        assert!(!__axle_stdlib_process_hasEnv(key_view));
        // Set + read back.
        __axle_stdlib_process_setEnv(key, value);
        let key_view = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        let v = __axle_stdlib_process_getEnv(key_view);
        assert_eq!(v.as_str(), "hello");
        // Unset.
        let key_view = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        __axle_stdlib_process_unsetEnv(key_view);
        let key_view = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        assert!(!__axle_stdlib_process_hasEnv(key_view));
    }
}
