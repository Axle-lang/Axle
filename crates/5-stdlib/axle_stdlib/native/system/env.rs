//! `std/env` — OS-standard directory lookups.
//!
//! Pure-Rust, no `dirs` / `directories` crate dependency. Falls
//! back to documented defaults when the relevant env var is
//! unset.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use std::path::PathBuf;

fn empty() -> AxleString {
    AxleString::empty()
}

#[axle_native]
fn __axle_stdlib_env_homeDir() -> AxleString {
    let home = if cfg!(windows) {
        std::env::var("USERPROFILE").ok().or_else(|| {
            // Fallback: HOMEDRIVE + HOMEPATH.
            let hd = std::env::var("HOMEDRIVE").ok()?;
            let hp = std::env::var("HOMEPATH").ok()?;
            Some(format!("{}{}", hd, hp))
        })
    } else {
        std::env::var("HOME").ok()
    };
    AxleString::from_rust(home.unwrap_or_default())
}

#[axle_native]
fn __axle_stdlib_env_tempDir() -> AxleString {
    AxleString::from_rust(std::env::temp_dir().to_string_lossy().into_owned())
}

#[axle_native]
fn __axle_stdlib_env_configDir() -> AxleString {
    let p: Option<PathBuf> = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join("Library").join("Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|h| h.join(".config"))
            })
    };
    p.map(|x| AxleString::from_rust(x.to_string_lossy().into_owned()))
        .unwrap_or_else(empty)
}

#[axle_native]
fn __axle_stdlib_env_cacheDir() -> AxleString {
    let p: Option<PathBuf> = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join("Library").join("Caches"))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|h| h.join(".cache"))
            })
    };
    p.map(|x| AxleString::from_rust(x.to_string_lossy().into_owned()))
        .unwrap_or_else(empty)
}

#[axle_native]
fn __axle_stdlib_env_dataDir() -> AxleString {
    let p: Option<PathBuf> = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join("Library").join("Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|h| h.join(".local").join("share"))
            })
    };
    p.map(|x| AxleString::from_rust(x.to_string_lossy().into_owned()))
        .unwrap_or_else(empty)
}

#[axle_native]
fn __axle_stdlib_env_currentExe(_err: *mut AxleException) -> AxleString {
    match std::env::current_exe() {
        Ok(p) => AxleString::from_rust(p.to_string_lossy().into_owned()),
        Err(e) => {
            // _err is unused — codegen omits the out-param; propagation
            // flows through AxleException::raise → axle_native_throw.
            AxleException::raise(
                exception_class_name::IO_EXCEPTION,
                &format!("currentExe: {}", e),
            );
            AxleString::empty()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_dir_is_non_empty() {
        let s = __axle_stdlib_env_tempDir();
        assert!(!s.as_str().is_empty());
    }

    #[test]
    fn current_exe_succeeds_in_tests() {
        let mut e = AxleException;
        let s = __axle_stdlib_env_currentExe(&mut e);
        // Inside cargo test, the test binary path is resolvable.
        assert!(!s.as_str().is_empty());
    }
}
