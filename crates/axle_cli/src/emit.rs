//! Binary emission: LLVM IR → object file → executable.
//!
//! Converts LLVM IR to native code via:
//! 1. Write IR to temporary .ll file
//! 2. Run `llc` to compile to object file (.o / .obj)
//! 3. Run system linker (`clang` / `link.exe`) to produce executable
//!
//! If linking is not available, can use `lli` to execute IR directly.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Emit LLVM IR to a binary executable.
///
/// Tries to compile and link normally. If linking fails (e.g., no linker available),
/// falls back to creating a wrapper script that uses `lli` to execute IR directly.
///
/// # Arguments
/// * `ir` - LLVM IR code as string
/// * `output` - Path where the binary should be written
///
/// # Returns
/// `Ok(())` on success
/// `Err(msg)` if compilation or linking fails completely
pub fn ir_to_binary(ir: &str, output: &Path) -> Result<(), String> {
    // Create a temporary directory for build artifacts
    let temp_dir = create_temp_dir()?;

    // Write LLVM IR to temporary file
    let ll_file = temp_dir.join("module.ll");
    write_ir_to_file(ir, &ll_file)?;

    // Compile IR to object file using llc
    let obj_file = temp_dir.join("module.o");
    compile_ir_to_object(&ll_file, &obj_file)?;

    // Try to link object file to executable
    match link_to_executable(&obj_file, output) {
        Ok(()) => {
            // Clean up temporary files on success
            let _ = fs::remove_dir_all(&temp_dir);
            Ok(())
        }
        Err(link_err) => {
            // If linking failed, try creating a wrapper script that uses lli
            eprintln!(
                "Warning: Linking failed ({}). Creating lli wrapper script instead.",
                link_err
            );

            // Keep IR file alongside the output for the wrapper to use
            let ir_output = output.with_extension("ll");
            fs::copy(&ll_file, &ir_output).map_err(|e| format!("Failed to copy IR file: {}", e))?;

            create_lli_wrapper(&ir_output, output)?;

            // Clean up temporary directory
            let _ = fs::remove_dir_all(&temp_dir);
            Ok(())
        }
    }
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

/// Link object file to executable using system linker.
fn link_to_executable(obj_file: &Path, output: &Path) -> Result<(), String> {
    let linker = get_system_linker()?;

    let mut cmd = Command::new(&linker);

    // Different linkers use different argument formats and entry point syntax
    if linker.ends_with("link.exe") || linker.ends_with("lld-link.exe") {
        // MSVC/lld-link linker on Windows: link.exe obj_file /out:output.exe /ENTRY:main
        cmd.arg(obj_file);
        cmd.arg(format!("/out:{}", output.display()));
        // Set main as entry point (avoids need for Windows CRT startup code)
        cmd.arg("/ENTRY:main");
    } else {
        // Unix linkers (clang/lld/gcc): linker obj_file -o output -e main
        cmd.arg(obj_file);
        cmd.arg("-o");
        cmd.arg(output);
        // Set main as entry point on Unix-like systems
        cmd.arg("-e");
        cmd.arg("main");
    }

    let output_cmd = cmd
        .output()
        .map_err(|e| format!("Failed to run linker: {}", e))?;

    if !output_cmd.status.success() {
        let stderr = String::from_utf8_lossy(&output_cmd.stderr);
        return Err(format!("Linker failed: {}", stderr));
    }

    Ok(())
}

/// Find the `llc` executable in the LLVM installation or PATH.
fn find_llc_executable() -> Result<String, String> {
    // Strategy 1: Check LLVM_SYS_180_PREFIX environment variable
    if let Ok(llvm_prefix) = std::env::var("LLVM_SYS_180_PREFIX") {
        let llc_path = Path::new(&llvm_prefix).join("bin").join(llc_exe_name());
        if llc_path.exists() {
            return Ok(llc_path.to_string_lossy().to_string());
        }
    }

    // Strategy 2: Try `llc` in PATH
    if let Ok(output) = Command::new(llc_exe_name()).arg("--version").output() {
        if output.status.success() {
            return Ok(llc_exe_name().to_string());
        }
    }

    // Strategy 3: Default LLVM installation paths
    let default_paths = vec![
        "C:\\Program Files\\LLVM\\bin\\llc.exe",
        "C:\\Program Files (x86)\\LLVM\\bin\\llc.exe",
        "/usr/bin/llc-18",
        "/usr/bin/llc",
        "/usr/local/bin/llc",
    ];

    for path in default_paths {
        if Path::new(path).exists() {
            return Ok(path.to_string());
        }
    }

    Err("Could not find llc executable. Install LLVM 18 or set LLVM_SYS_180_PREFIX environment variable.".to_string())
}

/// Get the system linker executable name.
///
/// Tries to find a linker in PATH. Currently returns an error since the native
/// linker path is not yet set up. Use `lld-link` (LLVM Linker) when available.
///
/// Environment variable `AXLE_LINKER` can override the default search.
fn get_system_linker() -> Result<String, String> {
    // Check environment variable first
    if let Ok(linker) = std::env::var("AXLE_LINKER") {
        if Command::new(&linker).arg("--version").output().is_ok() {
            return Ok(linker);
        }
    }

    // Try to find lld-link (preferred LLVM linker)
    let lld_name = if cfg!(windows) {
        "lld-link.exe"
    } else {
        "lld-link"
    };
    if Command::new(lld_name).arg("--version").output().is_ok() {
        return Ok(lld_name.to_string());
    }

    // Fallback to lld
    let lld_name = if cfg!(windows) { "lld.exe" } else { "lld" };
    if Command::new(lld_name).arg("--version").output().is_ok() {
        return Ok(lld_name.to_string());
    }

    Err("Native linker not found. Install lld-link (LLVM Linker) or set AXLE_LINKER environment variable.".to_string())
}

/// Get the platform-specific `llc` executable name.
fn llc_exe_name() -> &'static str {
    if cfg!(windows) {
        "llc.exe"
    } else {
        "llc"
    }
}

/// Create a wrapper script that uses `lli` to execute LLVM IR directly.
///
/// This is a fallback when the system linker is not available.
/// On Windows, creates a .bat script. On Unix, creates a shell script.
/// The IR file should be adjacent to the output file with a .ll extension.
fn create_lli_wrapper(ll_file: &Path, output: &Path) -> Result<(), String> {
    let lli_exe = if cfg!(windows) { "lli.exe" } else { "lli" };

    // Get the filename (not full path) of the IR file for relative reference
    let ll_filename = ll_file
        .file_name()
        .ok_or("Failed to get IR file name")?
        .to_string_lossy();

    if cfg!(windows) {
        // Create a .bat wrapper that uses %~dp0 for directory relative reference
        let bat_content = format!(
            "@echo off\nREM This is a wrapper script generated by axle CLI\nREM IR file: %~dp0{}\n\"{}\" \"%~dp0{}\" %*\n",
            ll_filename, lli_exe, ll_filename
        );
        fs::write(output, bat_content)
            .map_err(|e| format!("Failed to create executable wrapper: {}", e))?;
    } else {
        // Create a shell script wrapper using dirname
        let script_content = format!(
            "#!/bin/sh\nIR_DIR=\"$(dirname \"$0\")\"\nexec {} \"$IR_DIR/{}\" \"$@\"\n",
            lli_exe, ll_filename
        );
        fs::write(output, script_content)
            .map_err(|e| format!("Failed to create wrapper script: {}", e))?;

        // Make it executable on Unix
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(output, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("Failed to make script executable: {}", e))?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_llc_executable() {
        // This test checks that find_llc_executable doesn't panic
        // The actual result depends on the system having LLVM installed
        let result = find_llc_executable();
        // We don't assert success here since LLVM might not be installed in test env
        // Just verify it returns a Result
        let _ = result;
    }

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
        let _ = fs::create_dir_all(&temp_dir);
        let file_path = temp_dir.join("test.ll");

        let ir = "declare void @llvm.trap()";
        let result = write_ir_to_file(ir, &file_path);

        assert!(result.is_ok());
        assert!(file_path.exists());

        // Verify content
        let content = fs::read_to_string(&file_path).unwrap();
        assert_eq!(content, ir);

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn test_llc_exe_name() {
        let name = llc_exe_name();
        if cfg!(windows) {
            assert_eq!(name, "llc.exe");
        } else {
            assert_eq!(name, "llc");
        }
    }

    #[test]
    fn test_get_system_linker() {
        let result = get_system_linker();
        // Just check that it returns something (exact linker depends on system)
        let _ = result;
    }
}
