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
// On Unix we drive lld through the C compiler (cc / gcc / clang).
// The driver knows where libc, libpthread, libgcc_s, the dynamic
// linker and the CRT objects (crt1.o, crti.o, crtn.o) live on this
// distro — recreating those paths by hand would mean a per-distro
// matrix that breaks on every libc relocation. `-fuse-ld=<path>`
// keeps LLVM's lld as the actual linker.
const LINKER_UNIX_DRIVERS: &[&str] = &["cc", "gcc", "clang"];
const LINKER_VERSION_FLAG: &str = "--version";

// `ld.lld` candidates, preference order. Distros split the LLD
// binary across versioned names: `lld-18` ships `ld.lld-18` only,
// the meta `lld` package symlinks the unversioned `ld.lld`. LLD is
// version-independent at the ELF link level (a v14 lld links v18
// LLVM object files fine), so we accept any version found on PATH.
const LD_LLD_CANDIDATES: &[&str] = &[
    "ld.lld",
    "ld.lld-20",
    "ld.lld-19",
    "ld.lld-18",
    "ld.lld-17",
    "ld.lld-16",
    "ld.lld-15",
    "ld.lld-14",
];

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
// `/DEFAULTLIB:libcmt.lib` (static CRT) is mutually exclusive with
// `msvcrt.lib` (dynamic CRT), which the Windows linker setup below
// already selects — so libcmt is intentionally not wired up.
const LINKER_LIB_MSVCRT: &str = "/DEFAULTLIB:msvcrt.lib";
const LINKER_LIB_VCRUNTIME: &str = "/DEFAULTLIB:vcruntime.lib";

// Unix-specific flags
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
/// 3. Link using LLVM lld:
///    * Windows target → `lld-link.exe` directly (MSVC link.exe
///      shape, no driver needed).
///    * Unix target → `cc -fuse-ld=<resolved ld.lld>` so the C
///      compiler driver provides crt1.o / crti.o / crtn.o, the
///      dynamic linker, and the system libraries (`-lc -lpthread
///      -ldl -lgcc_s …`) already known to the host distro. The
///      `ld.lld` path is resolved at runtime so `lld-18` (versioned
///      binary only) and stock `lld` (unversioned alias) both work.
///
/// `target` drives triple selection, the `.obj` vs `.o` extension,
/// and the `lld-link` vs `lld` linker choice — anything that reads
/// `cfg!(windows)` here would silently ignore cross-compile requests.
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
    let axle_stdlib_path = find_axle_stdlib(target)?;
    let axle_runtime_path = find_axle_runtime(target)?;

    let mut cmd = if target.is_windows() {
        let linker = get_windows_linker()?;
        let mut c = Command::new(linker);
        configure_windows_linker(
            &mut c,
            obj_file,
            output,
            &axle_stdlib_path,
            &axle_runtime_path,
        );
        c
    } else {
        let unix = resolve_unix_linker()?;
        let mut c = Command::new(&unix.driver);
        configure_unix_linker(
            &mut c,
            obj_file,
            output,
            &axle_stdlib_path,
            &axle_runtime_path,
            &unix.lld,
        );
        c
    };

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

/// Configure cc-driver arguments for Unix.
///
/// We invoke `cc -fuse-ld=<abs path to ld.lld>` rather than `ld.lld`
/// directly. The C compiler driver auto-injects crt1.o / crti.o /
/// crtn.o, the right `-dynamic-linker`, and the system library
/// search paths (`-lc -lpthread -ldl -lgcc_s -lm` etc.) for the host
/// distro. lld remains the actual linker thanks to `-fuse-ld=`.
///
/// Why an absolute path: `-fuse-ld=lld` makes gcc/clang look for the
/// exact name `ld.lld` on PATH. Debian's `lld-18` package only ships
/// `ld.lld-18` — the unversioned name only exists when the meta
/// `lld` package is installed. Resolving the path ourselves removes
/// that coupling and keeps the deb dep flexible.
///
/// Entry point is the standard `_start` from crt1.o, which sets up
/// the CRT and calls `main`. Forcing `-e main` would skip CRT
/// initialisation and segfault on `main`'s return — `_start` is the
/// one that calls `exit()` cleanly.
fn configure_unix_linker(
    cmd: &mut Command,
    obj_file: &Path,
    output: &Path,
    axle_stdlib_path: &str,
    axle_runtime_path: &str,
    lld_path: &Path,
) {
    cmd.arg(format!("-fuse-ld={}", lld_path.display()));
    cmd.arg(obj_file);
    cmd.arg(axle_stdlib_path);
    cmd.arg(axle_runtime_path);
    cmd.arg(LINKER_OUTPUT_UNIX);
    cmd.arg(output);
    // pthread / dl / m are usually pulled in transitively by libc on
    // glibc, but Rust std references them directly — keep them
    // explicit so musl / static glibc setups work too.
    cmd.arg("-lpthread");
    cmd.arg("-ldl");
    cmd.arg("-lm");
    cmd.arg("-lrt");
    cmd.arg("-lutil");
}

/// Resolved Unix linker triple: which C compiler driver to invoke
/// (for CRT / system-libs glue) and which `ld.lld` binary to feed
/// into `-fuse-ld=` as an absolute path.
struct UnixLinker {
    driver: String,
    lld: PathBuf,
}

fn get_windows_linker() -> Result<&'static str, CodegenError> {
    if Command::new(LINKER_WINDOWS_CMD)
        .arg(LINKER_VERSION_FLAG)
        .output()
        .is_ok()
    {
        return Ok(LINKER_WINDOWS_CMD);
    }
    Err(emit_err(
        "Could not find lld-link.exe. Install LLVM 18 or ensure lld-link is in PATH.",
    ))
}

/// Pick a working `cc / gcc / clang` driver, plus the absolute path
/// to whichever `ld.lld[-N]` binary is present. We resolve the lld
/// path ourselves rather than relying on `-fuse-ld=lld` because the
/// driver searches PATH for the literal name `ld.lld`, and Debian's
/// `lld-18` package only installs `ld.lld-18` (the unversioned alias
/// is owned by the meta `lld` package).
fn resolve_unix_linker() -> Result<UnixLinker, CodegenError> {
    let lld = find_on_path(LD_LLD_CANDIDATES).ok_or_else(|| {
        emit_err(
            "Could not find ld.lld on PATH (looked for ld.lld, ld.lld-18, \
             ld.lld-17, … down to ld.lld-14). Install LLD: \
             `sudo apt install lld` (any version ≥ 14 works).",
        )
    })?;

    for driver in LINKER_UNIX_DRIVERS {
        if Command::new(driver)
            .arg(LINKER_VERSION_FLAG)
            .output()
            .is_ok()
        {
            return Ok(UnixLinker {
                driver: (*driver).to_string(),
                lld,
            });
        }
    }
    Err(emit_err(
        "Could not find a C compiler driver (cc / gcc / clang). \
         Install one (`sudo apt install gcc`) — Axle uses it to invoke \
         lld with the right system libs and CRT objects.",
    ))
}

/// Lightweight `which`: walk `$PATH` for the first candidate name
/// that resolves to an existing file. We avoid pulling the `which`
/// crate for one call site.
fn find_on_path(candidates: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for name in candidates {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Search for a compiled Axle library by stem name.
///
/// # Arguments
/// * `target` — picks `.lib` on Windows and `lib{stem}.a` everywhere
///   else so cross-compiling from Linux to Windows picks the right
///   suffix.
/// * `stem` — library stem (e.g., `"axle_stdlib"`).
/// * `env_var_full` — full path env var override (e.g., `"AXLE_STDLIB"`).
///
/// # Search order (distribution-friendly: relocatable layouts first,
/// nothing baked into the binary at build time)
/// 1. `<exe_dir>/{lib_name}` — standard `rustc` / `clang` layout: when
///    the user unzips a release archive, the `.exe` and `.lib` land
///    in the same folder.
/// 2. `<exe_dir>/lib/{lib_name}` — alternative `bin/` + `lib/` split.
/// 3. `<exe_dir>/../{lib_name}` — covers `cargo test` (test bin lives
///    in `target/{profile}/deps/`, the staticlib in `target/{profile}/`).
/// 4. `<exe_dir>/../lib/axle/{lib_name}` — FHS layout used by the
///    `.deb` package: binary at `/usr/bin/axle`, libs under
///    `/usr/lib/axle/`. Also covers any prefix install
///    (`<prefix>/bin/axle` ⇒ `<prefix>/lib/axle/<lib>`).
/// 5. `AXLE_STDLIB` / `AXLE_RUNTIME` env vars (explicit full-path override).
/// 6. `AXLE_LIB_DIR` env var (directory override).
/// 7. Typed `RuntimeLibNotFound` error.
///
/// No build-time absolute path is embedded — that would leak the
/// developer's workspace path into every published `axle.exe`.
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
        if std::path::Path::new(&path).exists() {
            return Ok(path);
        }
        tried.push(format!("{} env: {}", env_var_full, path));
    } else {
        tried.push(format!("{} env (unset)", env_var_full));
    }

    if let Ok(lib_dir) = std::env::var("AXLE_LIB_DIR") {
        let lib_path = std::path::Path::new(&lib_dir).join(&lib_name);
        if lib_path.exists() {
            return Ok(lib_path.display().to_string());
        }
        tried.push(format!("AXLE_LIB_DIR: {}", lib_path.display()));
    } else {
        tried.push("AXLE_LIB_DIR env (unset)".to_string());
    }

    let searched = tried
        .iter()
        .map(|p| format!("  - {}", p))
        .collect::<Vec<_>>()
        .join("\n");
    Err(CodegenError::RuntimeLibNotFound { lib_name, searched })
}

/// Find the axle_stdlib compiled library (staticlib: .lib on Windows, .a on Unix).
fn find_axle_stdlib(target: &TargetSpec) -> Result<String, CodegenError> {
    find_axle_lib(target, "axle_stdlib", "AXLE_STDLIB")
}

/// Find the axle_runtime compiled library (staticlib: .lib on Windows, .a on Unix).
fn find_axle_runtime(target: &TargetSpec) -> Result<String, CodegenError> {
    find_axle_lib(target, "axle_runtime", "AXLE_RUNTIME")
}

/// Pre-flight check: verify both runtime libraries are reachable
/// before any LLVM work runs. Called from
/// [`crate::compiler::Compiler::compile_hir_to_binary`] so a missing
/// `axle_stdlib.lib` surfaces as a typed `RuntimeLibNotFound` error
/// instead of being misclassified as `LLVM error: Failed to emit
/// binary: …` when the linker step blows up at the end of a long
/// codegen run.
pub(crate) fn verify_runtime_libs_available(target: &TargetSpec) -> Result<(), CodegenError> {
    find_axle_stdlib(target)?;
    find_axle_runtime(target)?;
    Ok(())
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

    /// `find_axle_lib` must pick the library suffix from the
    /// **target**, not the host, so cross-compile finds the right
    /// library. Exercise both Windows (`.lib`) and Unix
    /// (`libaxle_stdlib.a`) suffix selection.
    #[test]
    fn find_axle_lib_suffix_follows_target_not_host() {
        // SAFETY: `std::env::set_var` is `unsafe` in Rust 2024; we
        // isolate the mutation to this test and restore afterwards.
        #[allow(unused_unsafe)]
        let _ = unsafe {
            std::env::remove_var("AXLE_STDLIB");
        };

        // Force AXLE_LIB_DIR to a directory that doesn't contain
        // our stub so the lookup fails and the error message names
        // the target-shaped lib_name.
        let lib_dir = std::env::temp_dir().display().to_string();
        let _ = unsafe {
            std::env::set_var("AXLE_LIB_DIR", &lib_dir);
        };

        let windows = TargetSpec::new(Platform::Windows, Arch::X86_64);
        let linux = TargetSpec::new(Platform::Linux, Arch::X86_64);

        // Use a stem no real Axle staticlib uses, otherwise the
        // `<exe_dir>/..` lookup would find the genuine
        // `axle_stdlib.lib` in `target/{profile}/` and the test
        // would no longer reach the failure branch.
        let stem = "nonexistent_axle_stub_lib";

        let win_err = find_axle_lib(&windows, stem, "AXLE_STDLIB")
            .expect_err("should fail for nonexistent stub");
        let linux_err = find_axle_lib(&linux, stem, "AXLE_STDLIB")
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

        let _ = unsafe {
            std::env::remove_var("AXLE_LIB_DIR");
        };
    }
}
