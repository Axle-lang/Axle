//! Binary emission: LLVM IR → object file → executable.
//!
//! Converts LLVM IR to native code via pure LLVM toolchain:
//! 1. Write IR to temporary .ll file
//! 2. Run `llc` to compile to object file (.o / .obj)
//! 3. Run `lld`/`lld-link` (LLVM linker) to produce executable
//!
//! No platform-specific linkers (MSVC, clang). Full LLVM cross-platform.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Emit LLVM IR to native executable via LLVM toolchain.
///
/// Pipeline:
/// 1. Write IR to temporary .ll file
/// 2. Compile to object file using `llc`
/// 3. Link using LLVM linker (`lld-link` on Windows, `lld` on Unix)
///
/// # Arguments
/// * `ir` - LLVM IR code as string
/// * `output` - Path where the executable should be written
///
/// # Returns
/// `Ok(())` on success
/// `Err(msg)` if compilation or linking fails
pub fn ir_to_binary(ir: &str, output: &Path) -> Result<(), String> {
    // Create a temporary directory for build artifacts
    let temp_dir = create_temp_dir()?;

    // Write LLVM IR to temporary file
    let ll_file = temp_dir.join("module.ll");
    write_ir_to_file(ir, &ll_file)?;

    // Compile IR to object file using llc
    let obj_file = temp_dir.join(if cfg!(windows) {
        "module.obj"
    } else {
        "module.o"
    });
    compile_ir_to_object(&ll_file, &obj_file)?;

    // Link object file to executable using LLVM linker
    link_to_executable(&obj_file, output)?;

    // Clean up temporary directory
    let _ = fs::remove_dir_all(&temp_dir);
    Ok(())
}

/// Create a temporary directory for build artifacts.
fn create_temp_dir() -> Result<PathBuf, String> {
    let temp_base = std::env::temp_dir().join("axle_build");

    // Create base temp directory if it doesn't exist
    fs::create_dir_all(&temp_base)
        .map_err(|e| format!("Failed to create temp directory: {}", e))?;

    // Create a unique subdirectory
    let unique_dir = temp_base.join(format!("build_{}", std::process::id()));
    fs::create_dir_all(&unique_dir)
        .map_err(|e| format!("Failed to create unique temp directory: {}", e))?;

    Ok(unique_dir)
}

/// Write LLVM IR to a file.
fn write_ir_to_file(ir: &str, path: &Path) -> Result<(), String> {
    let mut file =
        fs::File::create(path).map_err(|e| format!("Failed to create IR file: {}", e))?;

    file.write_all(ir.as_bytes())
        .map_err(|e| format!("Failed to write IR to file: {}", e))?;

    Ok(())
}

/// Compile LLVM IR to object file using `llc`.
fn compile_ir_to_object(ir_file: &Path, obj_file: &Path) -> Result<(), String> {
    let llc_path = find_llc_executable()?;

    let output = Command::new(llc_path)
        .arg("-filetype=obj")
        .arg("-o")
        .arg(obj_file)
        .arg(ir_file)
        .output()
        .map_err(|e| format!("Failed to run llc: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("llc failed: {}", stderr));
    }

    Ok(())
}

/// Link object file to executable using LLVM linker.
fn link_to_executable(obj_file: &Path, output: &Path) -> Result<(), String> {
    let linker = get_llvm_linker()?;

    let mut cmd = Command::new(&linker);

    // Link against axle_stdlib (must succeed - it contains printf, FFI, etc.)
    let axle_stdlib_path = find_axle_stdlib()?;

    // Different linkers use different argument formats
    if cfg!(windows) {
        // lld-link on Windows: object + stdlib + system libs.
        // axle_stdlib is built with Rust std which needs C runtime, exception handling, and Windows APIs.
        cmd.arg(obj_file);
        cmd.arg(&axle_stdlib_path);
        cmd.arg(format!("/out:{}", output.display()));
        cmd.arg("/ENTRY:main");
        cmd.arg("/SUBSYSTEM:console");

        // Required for Rust std and transitive deps (reqwest, tokio, etc)
        // These are linked transitively through axle_stdlib but lld-link needs explicit /DEFAULTLIB
        cmd.arg("/DEFAULTLIB:kernel32.lib");    // Windows kernel (process, memory, etc)
        cmd.arg("/DEFAULTLIB:ntdll.lib");       // Windows native API
        cmd.arg("/DEFAULTLIB:user32.lib");      // Windows user API
        cmd.arg("/DEFAULTLIB:ws2_32.lib");      // Winsock (sockets for reqwest)
        cmd.arg("/DEFAULTLIB:advapi32.lib");    // Registry (winreg crate)
        cmd.arg("/DEFAULTLIB:userenv.lib");     // User environment (home directory)
        cmd.arg("/DEFAULTLIB:ucrt.lib");        // Universal C runtime (memcpy, memset, etc)
        cmd.arg("/DEFAULTLIB:libcmt.lib");      // C runtime static
        cmd.arg("/DEFAULTLIB:msvcrt.lib");      // C runtime dynamic
        cmd.arg("/DEFAULTLIB:vcruntime.lib");   // C++ runtime (exception handling)
    } else {
        // lld on Unix: lld obj libaxle_stdlib.a -o exe -e main
        cmd.arg(obj_file);
        cmd.arg(&axle_stdlib_path);
        cmd.arg("-o");
        cmd.arg(output);
        cmd.arg("-e");
        cmd.arg("main");
    }

    let output_cmd = cmd
        .output()
        .map_err(|e| format!("Failed to run LLVM linker: {}", e))?;

    if !output_cmd.status.success() {
        let stderr = String::from_utf8_lossy(&output_cmd.stderr);
        return Err(format!("Linker failed: {}", stderr));
    }

    Ok(())
}

/// Find the `llc` executable in PATH or LLVM installation.
fn find_llc_executable() -> Result<String, String> {
    let llc_name = if cfg!(windows) { "llc.exe" } else { "llc" };

    // Try LLVM_SYS_180_PREFIX environment variable first
    if let Ok(llvm_prefix) = std::env::var("LLVM_SYS_180_PREFIX") {
        let llc_path = Path::new(&llvm_prefix).join("bin").join(llc_name);
        if llc_path.exists() {
            return Ok(llc_path.to_string_lossy().to_string());
        }
    }

    // Try llc in PATH
    if Command::new(llc_name).arg("--version").output().is_ok() {
        return Ok(llc_name.to_string());
    }

    Err(format!(
        "Could not find llc executable. Install LLVM 18 or set LLVM_SYS_180_PREFIX environment variable."
    ))
}

/// Find LLVM linker (`lld-link` on Windows, `lld` on Unix).
fn get_llvm_linker() -> Result<String, String> {
    if cfg!(windows) {
        // Try lld-link on Windows
        if Command::new("lld-link.exe")
            .arg("--version")
            .output()
            .is_ok()
        {
            return Ok("lld-link.exe".to_string());
        }
        Err(
            "Could not find lld-link.exe. Install LLVM 18 or ensure lld-link is in PATH."
                .to_string(),
        )
    } else {
        // Try lld on Unix
        if Command::new("lld").arg("--version").output().is_ok() {
            return Ok("lld".to_string());
        }
        Err("Could not find lld. Install LLVM 18 or ensure lld is in PATH.".to_string())
    }
}

/// Find the axle_stdlib compiled library (staticlib: .lib on Windows, .a on Unix).
///
/// Priority:
/// 1. AXLE_STDLIB_PATH (configured at build time, embedded path to compiled library)
/// 2. AXLE_STDLIB environment variable (explicit full path override)
/// 3. AXLE_LIB_DIR environment variable (directory containing library with standard name)
/// 4. Fail with clear error message
fn find_axle_stdlib() -> Result<String, String> {
    let lib_name = if cfg!(windows) {
        "axle_stdlib.lib"
    } else {
        "libaxle_stdlib.a"
    };

    // Try the build-time configured path first (should be target/debug or target/release)
    let build_time_path = env!("AXLE_STDLIB_PATH");
    if std::path::Path::new(build_time_path).exists() {
        return Ok(build_time_path.to_string());
    }

    // Check AXLE_STDLIB override (explicit full path)
    if let Ok(path) = std::env::var("AXLE_STDLIB") {
        if std::path::Path::new(&path).exists() {
            return Ok(path);
        }
        return Err(format!("AXLE_STDLIB points to non-existent file: {}", path));
    }

    // Check AXLE_LIB_DIR (directory containing library)
    if let Ok(lib_dir) = std::env::var("AXLE_LIB_DIR") {
        let lib_path = std::path::Path::new(&lib_dir).join(lib_name);
        if lib_path.exists() {
            return Ok(lib_path.to_string_lossy().to_string());
        }
        // AXLE_LIB_DIR was set but the library does not exist inside it — fail explicitly
        return Err(format!(
            "AXLE_LIB_DIR is set to '{}' but '{}' not found there",
            lib_dir, lib_name
        ));
    }

    // Clear error directing user to set environment variables
    Err(format!(
        "Could not find axle_stdlib library.\n\n\
         The build script looked in: {}\n\n\
         To override, set one of:\n  \
         - AXLE_STDLIB: full path to {} (e.g., /path/to/{})\n  \
         - AXLE_LIB_DIR: directory containing {} (e.g., /path/to/lib/)",
        build_time_path, lib_name, lib_name, lib_name
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_temp_dir() {
        let result = create_temp_dir();
        assert!(result.is_ok());
        if let Ok(dir) = result {
            assert!(dir.exists());
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn test_write_ir_to_file() {
        let temp_dir = std::env::temp_dir().join("axle_test_write_ir");
        fs::create_dir_all(&temp_dir).unwrap();
        let file_path = temp_dir.join("test.ll");

        let ir = "declare void @llvm.trap()";
        let result = write_ir_to_file(ir, &file_path);

        assert!(result.is_ok());
        assert!(file_path.exists());

        // Verify content
        let content = fs::read_to_string(&file_path).unwrap();
        assert_eq!(content, ir);

        fs::remove_dir_all(temp_dir).unwrap();
    }
}
