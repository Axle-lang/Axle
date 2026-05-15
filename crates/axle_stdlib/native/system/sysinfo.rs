//! `std/sysinfo` — read-only host introspection.

use axle_runtime::marshal::AxleString;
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

#[axle_native]
fn __axle_stdlib_sysinfo_currentExe() -> AxleString {
    std::env::current_exe()
        .map(|p| AxleString::from_rust(p.to_string_lossy().into_owned()))
        .unwrap_or_else(|_| AxleString::empty())
}

#[axle_native]
fn __axle_stdlib_sysinfo_totalMemory() -> i64 {
    // No platform-agnostic fast path without `sysinfo` crate; we
    // return 0 to signal "unknown" and let callers fall back.
    // /proc/meminfo on Linux is parseable but cargo-machete would
    // flag a `procfs` dep for a single-line answer.
    0
}

#[axle_native]
fn __axle_stdlib_sysinfo_availableMemory() -> i64 {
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
    fn current_exe_resolves_in_tests() {
        let s = __axle_stdlib_sysinfo_currentExe();
        // Inside cargo test the path resolves to the test binary.
        assert!(!s.as_str().is_empty());
    }
}
