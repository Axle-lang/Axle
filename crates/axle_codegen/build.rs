// Build script for axle_codegen
// Configure LLVM 18 detection for llvm-sys crate
// Let llvm-sys handle all linking to avoid symbol duplication

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    // Determine LLVM root directory
    let llvm_root = determine_llvm_root();
    let llvm_root_str = llvm_root.to_string_lossy().to_string();

    // Set LLVM_SYS_180_PREFIX so llvm-sys crate can find LLVM
    // This is the ONLY thing we need to do - llvm-sys handles all linking
    println!("cargo:rustc-env=LLVM_SYS_180_PREFIX={}", llvm_root_str);

    // Tell Cargo to rerun if LLVM installation changes
    if llvm_root.join("lib").exists() {
        println!("cargo:rerun-if-changed={}/lib", llvm_root.display());
    }
    if llvm_root.join("include").exists() {
        println!("cargo:rerun-if-changed={}/include", llvm_root.display());
    }
}

/// Determine LLVM root directory with fallback strategies
fn determine_llvm_root() -> PathBuf {
    // Strategy 1: Check LLVM_SYS_180_PREFIX environment variable
    if let Ok(prefix) = env::var("LLVM_SYS_180_PREFIX") {
        let path = PathBuf::from(&prefix);
        if is_valid_llvm_root(&path) {
            return path;
        }
    }

    // Strategy 2: Try to find llvm-config in PATH
    if let Ok(output) = Command::new("llvm-config").arg("--prefix").output() {
        if output.status.success() {
            let prefix = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let path = PathBuf::from(&prefix);
            if is_valid_llvm_root(&path) {
                return path;
            }
        }
    }

    // Strategy 3: Default LLVM installation paths on Windows
    let default_paths = vec![
        "C:\\Program Files\\LLVM",
        "C:\\Program Files (x86)\\LLVM",
        "D:\\Program Files\\LLVM",
    ];

    for path_str in default_paths {
        let path = PathBuf::from(path_str);
        if is_valid_llvm_root(&path) {
            return path;
        }
    }

    // Fallback to default
    PathBuf::from("C:\\Program Files\\LLVM")
}

/// Check if a directory looks like a valid LLVM installation
fn is_valid_llvm_root(path: &PathBuf) -> bool {
    path.join("lib").exists() && path.join("include").exists()
}
