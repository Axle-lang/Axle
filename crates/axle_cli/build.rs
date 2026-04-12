//! Build script for axle_cli.
//! Locates the compiled axle_stdlib library and embeds its path.

use std::path::PathBuf;

fn main() {
    // Get the workspace root (parent of crates/)
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
    let cli_crate = PathBuf::from(&manifest_dir);
    let workspace_root = cli_crate
        .parent()
        .expect("CLI crate should be in crates/")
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

    // Emit the path as a cfg variable
    println!("cargo:rustc-env=AXLE_STDLIB_PATH={}", stdlib_path.display());
}
