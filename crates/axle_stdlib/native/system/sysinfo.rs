//! `std/sysinfo` — read-only host introspection.

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_sysinfo_cpuCount() -> i32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as i32)
        .unwrap_or(1)
}

#[axle_native]
fn __axle_stdlib_sysinfo_pageSize() -> i64 {
    // Without a sysconf binding we use the conventional 4 KiB
    // assumption on every supported platform. Programs that need
    // the *real* page size for mmap alignment should query via FFI.
    4096
}

#[axle_native]
fn __axle_stdlib_sysinfo_hostname() -> AxleString {
    let host = if cfg!(windows) {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    } else {
        std::env::var("HOSTNAME").unwrap_or_else(|_| {
            // Fallback: read /etc/hostname if accessible.
            std::fs::read_to_string("/etc/hostname")
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        })
    };
    AxleString::from_rust(host)
}

#[axle_native]
fn __axle_stdlib_sysinfo_username() -> AxleString {
    let user = if cfg!(windows) {
        std::env::var("USERNAME").unwrap_or_default()
    } else {
        std::env::var("USER").unwrap_or_default()
    };
    AxleString::from_rust(user)
}

// Named `exePath` (not `currentExe`) to avoid colliding with
// `std/env::currentExe` — per-module FFI name shadowing routed both
// to the same binding, producing spurious "may throw IOException"
// errors at every sysinfo call site.
#[axle_native]
fn __axle_stdlib_sysinfo_exePath() -> AxleString {
    std::env::current_exe()
        .map(|p| AxleString::from_rust(p.to_string_lossy().into_owned()))
        .unwrap_or_else(|_| AxleString::empty())
}

#[axle_native]
fn __axle_stdlib_sysinfo_totalMemory(_err: *mut AxleException) -> i64 {
    AxleException::raise(
        exception_class_name::UNSUPPORTED_OPERATION,
        "sysinfo::totalMemory(): not implemented — needs a platform-specific syscall binding.",
    );
    0
}

#[axle_native]
fn __axle_stdlib_sysinfo_availableMemory(_err: *mut AxleException) -> i64 {
    AxleException::raise(
        exception_class_name::UNSUPPORTED_OPERATION,
        "sysinfo::availableMemory(): not implemented — needs a platform-specific syscall binding.",
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_count_is_positive() {
        assert!(__axle_stdlib_sysinfo_cpuCount() >= 1);
    }

    #[test]
    fn page_size_is_4k() {
        assert_eq!(__axle_stdlib_sysinfo_pageSize(), 4096);
    }

    #[test]
    fn exe_path_resolves_in_tests() {
        let s = __axle_stdlib_sysinfo_exePath();
        // Inside cargo test the path resolves to the test binary.
        assert!(!s.as_str().is_empty());
    }
}
