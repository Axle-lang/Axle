//! Build script for axle_codegen.
//! Locates the compiled axle_stdlib and axle_runtime libraries and embeds their paths.

use std::path::PathBuf;

fn main() {
    // Get the workspace root (parent of crates/)
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
    let codegen_crate = PathBuf::from(&manifest_dir);
    let workspace_root = codegen_crate
        .parent()
        .expect("codegen crate should be in crates/")
        .parent()
        .expect("crates should have parent");

    // Define the stdlib path (relative to workspace root)
    let profile = std::env::var("PROFILE").expect("PROFILE not set");
    let stdlib_path = workspace_root
        .join("target")
        .join(&profile)
        .join(if cfg!(windows) {
            "axle_stdlib.lib"
        } else {
            "libaxle_stdlib.a"
        });

    // Define the runtime path (relative to workspace root)
    let runtime_path = workspace_root
        .join("target")
        .join(&profile)
        .join(if cfg!(windows) {
            "axle_runtime.lib"
        } else {
            "libaxle_runtime.a"
        });

    // Emit the paths as environment variables
    println!("cargo:rustc-env=AXLE_STDLIB_PATH={}", stdlib_path.display());
    println!(
        "cargo:rustc-env=AXLE_RUNTIME_PATH={}",
        runtime_path.display()
    );
}
