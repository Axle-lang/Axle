//! `rustc` command builder for single-file Rust benchmarks.
//!
//! Same `-O0..-O3` mapping as clang++, expressed via `-C opt-level=N`.
//! `-C target-cpu=native` matches the C++ side so neither variant
//! is handicapped on host-specific ISA extensions.

use std::path::Path;

use crate::consts::{
    BIN_RUSTC, FLAG_OUTPUT_SHORT, RUST_EDITION_FLAG, RUST_OPT_C, RUST_OPT_LEVEL_PREFIX,
    RUST_TARGET_CPU_NATIVE,
};

/// Build the `rustc` invocation for a single-file Rust benchmark.
pub fn build_rust_command(source: &Path, output: &Path, opt_level: u8) -> Vec<String> {
    vec![
        BIN_RUSTC.to_string(),
        RUST_EDITION_FLAG.to_string(),
        RUST_OPT_C.to_string(),
        format!("{}{}", RUST_OPT_LEVEL_PREFIX, opt_level.min(3)),
        RUST_OPT_C.to_string(),
        RUST_TARGET_CPU_NATIVE.to_string(),
        source.display().to_string(),
        FLAG_OUTPUT_SHORT.to_string(),
        output.display().to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn rust_command_shape() {
        let src = PathBuf::from("/tmp/a.rs");
        let out = PathBuf::from("/tmp/a");
        let cmd = build_rust_command(&src, &out, 2);
        assert_eq!(cmd[0], BIN_RUSTC);
        let expected_opt = format!("{}{}", RUST_OPT_LEVEL_PREFIX, 2);
        assert!(cmd.iter().any(|a| a == &expected_opt));
    }
}
