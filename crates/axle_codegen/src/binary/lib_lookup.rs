//! Locate the precompiled Axle staticlibs (`libaxle_stdlib.a` /
//! `libaxle_runtime.a`, or their `.lib` counterparts on Windows) at
//! link time.
//!
//! Search is **relocatable**: nothing baked into the binary at build
//! time, so unzipping a release archive anywhere on disk Just Works.

use std::path::Path;

use crate::error::CodegenError;
use crate::target::TargetSpec;
use axle_common::abi::libraries;

/// Search for a compiled Axle library by stem name.
///
/// # Arguments
/// * `target` — picks `.lib` on Windows, `lib{stem}.a` elsewhere, so
///   cross-compiling from Linux to Windows picks the right suffix.
/// * `stem` — library stem (e.g., `"axle_stdlib"`).
/// * `env_var_full` — full-path env var override (e.g., `"AXLE_STDLIB"`).
///
/// # Search order (relocatable layouts first)
/// 1. `<exe_dir>/{lib_name}` — standard `rustc` / `clang` layout.
/// 2. `<exe_dir>/lib/{lib_name}` — `bin/` + `lib/` split.
/// 3. `<exe_dir>/../{lib_name}` — `cargo test` (test bin in
///    `target/{profile}/deps/`, staticlib in `target/{profile}/`).
/// 4. `<exe_dir>/../lib/axle/{lib_name}` — Debian FHS / prefix
///    install: binary at `<prefix>/bin/axle`, libs under
///    `<prefix>/lib/axle/`.
/// 5. `AXLE_STDLIB` / `AXLE_RUNTIME` env (explicit full-path override).
/// 6. `AXLE_LIB_DIR` env (directory override).
/// 7. Typed `RuntimeLibNotFound` error.
fn find_axle_lib(
    target: &TargetSpec,
    stem: &str,
    env_var_full: &str,
) -> Result<String, CodegenError> {
    let lib_name = if target.is_windows() {
        format!("{}.lib", stem)
    } else {
        format!("lib{}.a", stem)
    };

    let mut tried: Vec<String> = Vec::with_capacity(6);

    // (1)–(4): relocatable lookup around the running exe.
    // `current_exe()` can fail on exotic platforms (chroot, /proc
    // unreadable) — treat that as "no relocatable lookup possible".
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            let parent = exe_dir.parent();
            let candidates = [
                exe_dir.join(&lib_name),
                exe_dir.join("lib").join(&lib_name),
                parent.map(|p| p.join(&lib_name)).unwrap_or_default(),
                parent
                    .map(|p| p.join("lib").join("axle").join(&lib_name))
                    .unwrap_or_default(),
            ];
            for c in candidates {
                if c.as_os_str().is_empty() {
                    continue;
                }
                if c.exists() {
                    return Ok(c.display().to_string());
                }
                tried.push(c.display().to_string());
            }
        }
    }

    if let Ok(path) = std::env::var(env_var_full) {
        if Path::new(&path).exists() {
            return Ok(path);
        }
        tried.push(format!("{} env: {}", env_var_full, path));
    } else {
        tried.push(format!("{} env (unset)", env_var_full));
    }

    if let Ok(lib_dir) = std::env::var(libraries::LIB_DIR_ENV) {
        let lib_path = Path::new(&lib_dir).join(&lib_name);
        if lib_path.exists() {
            return Ok(lib_path.display().to_string());
        }
        tried.push(format!(
            "{}: {}",
            libraries::LIB_DIR_ENV,
            lib_path.display()
        ));
    } else {
        tried.push(format!("{} env (unset)", libraries::LIB_DIR_ENV));
    }

    let searched = tried
        .iter()
        .map(|p| format!("  - {}", p))
        .collect::<Vec<_>>()
        .join("\n");
    Err(CodegenError::RuntimeLibNotFound { lib_name, searched })
}

pub(super) fn find_axle_stdlib(target: &TargetSpec) -> Result<String, CodegenError> {
    find_axle_lib(target, libraries::STDLIB_STEM, libraries::STDLIB_PATH_ENV)
}

pub(super) fn find_axle_runtime(target: &TargetSpec) -> Result<String, CodegenError> {
    find_axle_lib(target, libraries::RUNTIME_STEM, libraries::RUNTIME_PATH_ENV)
}

/// Pre-flight check: verify both runtime libraries are reachable
/// before any LLVM work runs. Called from
/// [`crate::compiler::Compiler::compile_hir_to_binary`] so a missing
/// staticlib surfaces as a typed `RuntimeLibNotFound` instead of
/// `LLVM error: Failed to emit binary: …` from a doomed link step.
pub(crate) fn verify_runtime_libs_available(target: &TargetSpec) -> Result<(), CodegenError> {
    find_axle_stdlib(target)?;
    find_axle_runtime(target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::{Arch, Platform};

    /// `find_axle_lib` must pick the library suffix from the
    /// **target**, not the host, so cross-compile finds the right
    /// library. Exercise both Windows (`.lib`) and Unix
    /// (`libaxle_stdlib.a`) suffix selection.
    #[test]
    fn find_axle_lib_suffix_follows_target_not_host() {
        // SAFETY: `std::env::set_var` is `unsafe` in Rust 2024; we
        // isolate the mutation to this test and restore afterwards.
        #[allow(unused_unsafe)]
        unsafe {
            std::env::remove_var(libraries::STDLIB_PATH_ENV);
        }

        // Force AXLE_LIB_DIR to a directory that doesn't contain
        // our stub so the lookup fails and the error message names
        // the target-shaped lib_name.
        let lib_dir = std::env::temp_dir().display().to_string();
        unsafe {
            std::env::set_var(libraries::LIB_DIR_ENV, &lib_dir);
        }

        let windows = TargetSpec::new(Platform::Windows, Arch::X86_64);
        let linux = TargetSpec::new(Platform::Linux, Arch::X86_64);

        // Use a stem no real Axle staticlib uses, otherwise the
        // `<exe_dir>/..` lookup would find the genuine
        // `axle_stdlib.lib` in `target/{profile}/` and the test
        // would no longer reach the failure branch.
        let stem = "nonexistent_axle_stub_lib";

        let win_err = find_axle_lib(&windows, stem, libraries::STDLIB_PATH_ENV)
            .expect_err("should fail for nonexistent stub");
        let linux_err = find_axle_lib(&linux, stem, libraries::STDLIB_PATH_ENV)
            .expect_err("should fail for nonexistent stub");

        let win_msg = format!("{}", win_err);
        let linux_msg = format!("{}", linux_err);
        assert!(
            win_msg.contains("nonexistent_axle_stub_lib.lib"),
            "windows target should look for `.lib`, got {}",
            win_msg
        );
        assert!(
            linux_msg.contains("libnonexistent_axle_stub_lib.a"),
            "unix target should look for `lib{{stem}}.a`, got {}",
            linux_msg
        );

        unsafe {
            std::env::remove_var(libraries::LIB_DIR_ENV);
        }
    }
}
