//! Binary emission: LLVM IR → object file → executable.
//!
//! Converts LLVM Module to native code via LLVM toolchain:
//! 1. Use inkwell's TargetMachine to compile Module to object file (.o / .obj)
//! 2. Run `lld`/`lld-link` (LLVM linker) to produce executable
//!
//! No external `llc` dependency — uses inkwell for compilation.

use crate::error::{emit_err, CodegenError};
use crate::target::TargetSpec;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// ============================================================================
// Output File Names
// ============================================================================

const OBJ_FILE_WINDOWS: &str = "module.obj";
const OBJ_FILE_UNIX: &str = "module.o";

// ============================================================================
// Build Directory Constants
// ============================================================================

const BUILD_DIR_PREFIX: &str = "build_";
const BUILD_BASE_DIR: &str = "axle_build";

// ============================================================================
// LLVM Target
// ============================================================================

const GENERIC_CPU: &str = "generic";

// ============================================================================
// Linker Configuration
// ============================================================================

// Linker tools (executables)
const LINKER_WINDOWS_CMD: &str = "lld-link.exe";
const LINKER_UNIX_CMD: &str = "lld";
const LINKER_VERSION_FLAG: &str = "--version";

// Windows-specific flags and defaults
const LINKER_ENTRY_POINT_WINDOWS: &str = "/ENTRY:main";
const LINKER_SUBSYSTEM_CONSOLE: &str = "/SUBSYSTEM:console";
const LINKER_LIB_KERNEL32: &str = "/DEFAULTLIB:kernel32.lib";
const LINKER_LIB_NTDLL: &str = "/DEFAULTLIB:ntdll.lib";
const LINKER_LIB_USER32: &str = "/DEFAULTLIB:user32.lib";
const LINKER_LIB_WS2_32: &str = "/DEFAULTLIB:ws2_32.lib";
const LINKER_LIB_ADVAPI32: &str = "/DEFAULTLIB:advapi32.lib";
const LINKER_LIB_USERENV: &str = "/DEFAULTLIB:userenv.lib";
const LINKER_LIB_UCRT: &str = "/DEFAULTLIB:ucrt.lib";
// Audit E10 / BUG-CG-14: the `/DEFAULTLIB:libcmt.lib` constant used
// to live here but was never referenced — it's mutually exclusive
// with `msvcrt.lib` (dynamic CRT) which the Windows linker setup does
// select. Dropped to avoid a stale dead-code warning.
const LINKER_LIB_MSVCRT: &str = "/DEFAULTLIB:msvcrt.lib";
const LINKER_LIB_VCRUNTIME: &str = "/DEFAULTLIB:vcruntime.lib";

// Unix-specific flags
const LINKER_ENTRY_POINT_UNIX: &str = "-e";
const LINKER_MAIN_SYMBOL: &str = "main";
const LINKER_OUTPUT_UNIX: &str = "-o";

use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::Module;
use inkwell::targets::{CodeModel, FileType, InitializationConfig, RelocMode, Target};
use inkwell::OptimizationLevel;

/// Emit a Module to a native executable via LLVM toolchain.
///
/// Pipeline:
/// 1. Tag the module with `target.triple()` so inkwell's
///    `TargetMachine` generates code for the right architecture.
/// 2. Compile Module to object file using inkwell.
/// 3. Link using LLVM linker (`lld-link` for a Windows target,
///    `lld` otherwise).
///
/// Audit E9 / BUG-CG-12/13: the old implementation ignored the
/// supplied `TargetSpec` and used `cfg!(windows)` of the *host* to
/// decide both the object-file extension and the linker shape. So
/// `Compiler::with_target(…)` was silently cosmetic — cross-compile
/// couldn't work. Threading `target` through fixes the triple
/// selection, the `.obj` vs `.o` choice, and the `lld-link` vs
/// `lld` linker choice.
pub fn module_to_binary(
    _context: &Context,
    module: &Module,
    target: &TargetSpec,
    output: &Path,
) -> Result<(), CodegenError> {
    // Make sure the LLVM module knows which target it's compiling
    // for — `compile_module_to_object` reads `module.get_triple()`.
    module.set_triple(&inkwell::targets::TargetTriple::create(target.triple()));

    let temp_dir = create_temp_dir()?;

    let obj_file = temp_dir.join(if target.is_windows() {
        OBJ_FILE_WINDOWS
    } else {
        OBJ_FILE_UNIX
    });
    compile_module_to_object(module, &obj_file)?;

    link_to_executable(target, &obj_file, output)?;

    if let Err(e) = fs::remove_dir_all(&temp_dir) {
        eprintln!(
            "Warning: Failed to clean up temporary directory {:?}: {}",
            temp_dir, e
        );
    }
    Ok(())
}

/// Emit LLVM IR string to a native executable via LLVM toolchain (backward compatibility).
///
/// # Arguments
/// * `ir` - LLVM IR code as string
/// * `output` - Path where the executable should be written
///
/// # Returns
/// `Ok(())` on success
/// `Err(CodegenError)` if compilation or linking fails
pub fn ir_to_binary(ir: &str, target: &TargetSpec, output: &Path) -> Result<(), CodegenError> {
    // Create context and parse IR string
    let context = Context::create();

    // Create MemoryBuffer from IR string
    let memory_buffer = MemoryBuffer::create_from_memory_range(ir.as_bytes(), "module");

    let module = context
        .create_module_from_ir(memory_buffer)
        .map_err(|e| emit_err(format!("Failed to parse LLVM IR: {:?}", e)))?;

    module_to_binary(&context, &module, target, output)
}

/// Compile LLVM Module to object file using inkwell's TargetMachine.
fn compile_module_to_object(module: &Module, obj_file: &Path) -> Result<(), CodegenError> {
    // Initialize LLVM targets
    Target::initialize_all(&InitializationConfig::default());

    // Get the target triple from the module
    let target_triple = module.get_triple();

    // Get target from triple
    let target = Target::from_triple(&target_triple)
        .map_err(|e| emit_err(format!("Failed to get target: {:?}", e)))?;

    // Create target machine with appropriate settings
    let target_machine = target
        .create_target_machine(
            &target_triple,
            GENERIC_CPU,
            "",
            OptimizationLevel::Default,
            RelocMode::PIC,
            CodeModel::Small,
        )
        .ok_or_else(|| emit_err("Failed to create target machine"))?;

    // Compile module to object file
    target_machine
        .write_to_file(module, FileType::Object, obj_file)
        .map_err(|e| emit_err(format!("Failed to emit object file: {:?}", e)))?;

    Ok(())
}

/// Link object file to executable using LLVM linker. Picks the
/// linker binary and command shape from the target (not the host),
/// so cross-compile to a Windows target uses `lld-link` even when
/// the compilation is running on Linux.
fn link_to_executable(
    target: &TargetSpec,
    obj_file: &Path,
    output: &Path,
) -> Result<(), CodegenError> {
    let linker = get_llvm_linker(target)?;
    let axle_stdlib_path = find_axle_stdlib(target)?;
    let axle_runtime_path = find_axle_runtime(target)?;

    let mut cmd = Command::new(&linker);

    if target.is_windows() {
        configure_windows_linker(
            &mut cmd,
            obj_file,
            output,
            &axle_stdlib_path,
            &axle_runtime_path,
        );
    } else {
        configure_unix_linker(
            &mut cmd,
            obj_file,
            output,
            &axle_stdlib_path,
            &axle_runtime_path,
        );
    }

    let output_cmd = cmd
        .output()
        .map_err(|e| emit_err(format!("Failed to run LLVM linker: {}", e)))?;

    if !output_cmd.status.success() {
        let stderr = String::from_utf8_lossy(&output_cmd.stderr);
        return Err(emit_err(format!("Linker failed: {}", stderr)));
    }

    Ok(())
}

/// Create a temporary directory for build artifacts.
fn create_temp_dir() -> Result<PathBuf, CodegenError> {
    let temp_base = std::env::temp_dir().join(BUILD_BASE_DIR);

    // Create base temp directory if it doesn't exist
    fs::create_dir_all(&temp_base)
        .map_err(|e| emit_err(format!("Failed to create temp directory: {}", e)))?;

    // Create a unique subdirectory
    let unique_dir = temp_base.join(format!("{}{}", BUILD_DIR_PREFIX, std::process::id()));
    fs::create_dir_all(&unique_dir)
        .map_err(|e| emit_err(format!("Failed to create unique temp directory: {}", e)))?;

    Ok(unique_dir)
}

/// Configure lld-link arguments for Windows.
fn configure_windows_linker(
    cmd: &mut Command,
    obj_file: &Path,
    output: &Path,
    axle_stdlib_path: &str,
    axle_runtime_path: &str,
) {
    cmd.arg(obj_file);
    cmd.arg(axle_stdlib_path);
    cmd.arg(axle_runtime_path);
    cmd.arg(format!("/out:{}", output.display()));
    cmd.arg(LINKER_ENTRY_POINT_WINDOWS);
    cmd.arg(LINKER_SUBSYSTEM_CONSOLE);

    // Required for Rust std and transitive deps (reqwest, tokio, etc)
    cmd.arg(LINKER_LIB_KERNEL32); // Windows kernel
    cmd.arg(LINKER_LIB_NTDLL); // Windows native API
    cmd.arg(LINKER_LIB_USER32); // Windows user API
    cmd.arg(LINKER_LIB_WS2_32); // Winsock (sockets)
    cmd.arg(LINKER_LIB_ADVAPI32); // Registry
    cmd.arg(LINKER_LIB_USERENV); // User environment
    cmd.arg(LINKER_LIB_UCRT); // Universal C runtime
    // NOTE: LINKER_LIB_LIBCMT intentionally excluded; mutually exclusive with MSVCRT
    cmd.arg(LINKER_LIB_MSVCRT); // C runtime dynamic
    cmd.arg(LINKER_LIB_VCRUNTIME); // C++ runtime
}

/// Configure lld arguments for Unix.
fn configure_unix_linker(
    cmd: &mut Command,
    obj_file: &Path,
    output: &Path,
    axle_stdlib_path: &str,
    axle_runtime_path: &str,
) {
    cmd.arg(obj_file);
    cmd.arg(axle_stdlib_path);
    cmd.arg(axle_runtime_path);
    cmd.arg(LINKER_OUTPUT_UNIX);
    cmd.arg(output);
    cmd.arg(LINKER_ENTRY_POINT_UNIX);
    cmd.arg(LINKER_MAIN_SYMBOL);
}

/// Find LLVM linker (`lld-link` for a Windows target, `lld`
/// otherwise). Driven by `target`, not the host — so cross-compile
/// to Windows from a Linux host still tries `lld-link`.
fn get_llvm_linker(target: &TargetSpec) -> Result<String, CodegenError> {
    if target.is_windows() {
        if Command::new(LINKER_WINDOWS_CMD)
            .arg(LINKER_VERSION_FLAG)
            .output()
            .is_ok()
        {
            return Ok(LINKER_WINDOWS_CMD.to_string());
        }
        Err(emit_err(
            "Could not find lld-link.exe. Install LLVM 18 or ensure lld-link is in PATH.",
        ))
    } else {
        if Command::new(LINKER_UNIX_CMD)
            .arg(LINKER_VERSION_FLAG)
            .output()
            .is_ok()
        {
            return Ok(LINKER_UNIX_CMD.to_string());
        }
        Err(emit_err(
            "Could not find lld. Install LLVM 18 or ensure lld is in PATH.",
        ))
    }
}

/// Search for a compiled Axle library by stem name.
///
/// # Arguments
/// * `target` - Target triple (NOT the host) — picks `.lib` on Windows
///   and `lib{stem}.a` everywhere else. Fixes audit §2.5
///   BUG-CG-cross-lib-suffix: the old implementation read `cfg!(windows)`
///   on the host so cross-compiling from Linux to Windows looked for
///   `libaxle_stdlib.a` and failed before reaching the linker.
/// * `stem` - Library stem (e.g., "axle_stdlib")
/// * `build_time_path` - Path embedded at build time via build.rs env!()
/// * `env_var_full` - Full path environment variable name (e.g., "AXLE_STDLIB")
///
/// # Search order
/// 1. Build-time path (if it exists)
/// 2. Environment variable override (full path)
/// 3. AXLE_LIB_DIR with standard library name
/// 4. Error with guidance
fn find_axle_lib(
    target: &TargetSpec,
    stem: &str,
    build_time_path: &str,
    env_var_full: &str,
) -> Result<String, CodegenError> {
    let lib_name = if target.is_windows() {
        format!("{}.lib", stem)
    } else {
        format!("lib{}.a", stem)
    };

    if std::path::Path::new(build_time_path).exists() {
        return Ok(build_time_path.to_string());
    }

    if let Ok(path) = std::env::var(env_var_full) {
        if std::path::Path::new(&path).exists() {
            return Ok(path);
        }
        return Err(emit_err(format!(
            "{} points to non-existent file: {}",
            env_var_full, path
        )));
    }

    if let Ok(lib_dir) = std::env::var("AXLE_LIB_DIR") {
        let lib_path = std::path::Path::new(&lib_dir).join(&lib_name);
        if lib_path.exists() {
            return Ok(lib_path.display().to_string());
        }
        return Err(emit_err(format!(
            "AXLE_LIB_DIR set to '{}' but '{}' not found there",
            lib_dir, lib_name
        )));
    }

    Err(emit_err(format!(
        "Could not find {} library.\n\n\
         Searched in: {}\n\n\
         Override with:\n  \
         - {}: full path (e.g., /path/to/{})\n  \
         - AXLE_LIB_DIR: directory (e.g., /path/to/lib/)",
        stem, build_time_path, env_var_full, lib_name
    )))
}

/// Find the axle_stdlib compiled library (staticlib: .lib on Windows, .a on Unix).
fn find_axle_stdlib(target: &TargetSpec) -> Result<String, CodegenError> {
    find_axle_lib(target, "axle_stdlib", env!("AXLE_STDLIB_PATH"), "AXLE_STDLIB")
}

/// Find the axle_runtime compiled library (staticlib: .lib on Windows, .a on Unix).
fn find_axle_runtime(target: &TargetSpec) -> Result<String, CodegenError> {
    find_axle_lib(target, "axle_runtime", env!("AXLE_RUNTIME_PATH"), "AXLE_RUNTIME")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::{Arch, Platform};

    #[test]
    fn test_create_temp_dir() {
        let result = create_temp_dir();
        assert!(result.is_ok());
        if let Ok(dir) = result {
            assert!(dir.exists());
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// BUG-CG-cross-lib-suffix (audit §2.5): `find_axle_lib` must
    /// pick the library suffix from the **target**, not the host,
    /// so cross-compiling from one platform to another finds the
    /// right library. Exercise both Windows (`.lib`) and Unix
    /// (`libaxle_stdlib.a`) suffix selection through a stubbed
    /// `AXLE_STDLIB` path — if the function asked the host `cfg`,
    /// one of the two asserts would never fire on a given CI
    /// runner.
    #[test]
    fn find_axle_lib_suffix_follows_target_not_host() {
        // Test via the AXLE_STDLIB env override path — we don't
        // care whether the stubbed path exists, only that the
        // error produced by each target mentions the target-shaped
        // library name (so we know the suffix came from `target`).
        let temp = std::env::temp_dir();
        let fake_path = temp.join("axle_cross_lib_fake_stub");

        // SAFETY: `std::env::set_var` is `unsafe` in Rust 2024; we
        // isolate the mutation to this test and restore afterwards.
        // The `tests` harness is single-threaded by default for
        // this test (cargo --test-threads=1 not required — env vars
        // touched here are unique to this test).
        #[allow(unused_unsafe)]
        let _ = unsafe {
            std::env::remove_var("AXLE_STDLIB");
        };

        // No AXLE_STDLIB override ⇒ falls through the AXLE_LIB_DIR
        // branch, which reports the target-shaped lib_name on
        // failure. Force AXLE_LIB_DIR to something that exists but
        // doesn't contain our stub so we hit the "{lib_name} not
        // found there" error and can assert the suffix.
        let lib_dir = temp.display().to_string();
        let _ = unsafe {
            std::env::set_var("AXLE_LIB_DIR", &lib_dir);
        };

        let windows = TargetSpec::new(Platform::Windows, Arch::X86_64);
        let linux = TargetSpec::new(Platform::Linux, Arch::X86_64);

        let win_err = find_axle_lib(
            &windows,
            "axle_stdlib",
            &fake_path.display().to_string(),
            "AXLE_STDLIB",
        )
        .expect_err("should fail without AXLE_STDLIB");
        let linux_err = find_axle_lib(
            &linux,
            "axle_stdlib",
            &fake_path.display().to_string(),
            "AXLE_STDLIB",
        )
        .expect_err("should fail without AXLE_STDLIB");

        let win_msg = format!("{:?}", win_err);
        let linux_msg = format!("{:?}", linux_err);
        assert!(
            win_msg.contains("axle_stdlib.lib"),
            "windows target should look for `.lib`, got {}",
            win_msg
        );
        assert!(
            linux_msg.contains("libaxle_stdlib.a"),
            "unix target should look for `lib{{stem}}.a`, got {}",
            linux_msg
        );

        let _ = unsafe {
            std::env::remove_var("AXLE_LIB_DIR");
        };
    }
}
