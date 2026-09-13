//! `clang++` command builder for single-file C++ benchmarks.
//!
//! Mirrors the `O0..O3` levels the Axle CLI accepts (mapped to
//! `-O0..-O3` clang flags). `-march=native` is always set so the
//! benchmark exercises every ISA extension the host CPU exposes —
//! anything else would handicap C++ relative to the Axle baseline,
//! which already vectorises against the host CPU via
//! `axle_codegen::host_simd_capabilities`.

use std::path::Path;

use crate::consts::{BIN_CLANG, CPP_MARCH_NATIVE, CPP_STD_FLAG, FLAG_OUTPUT_SHORT};

/// Build the `clang++` invocation for a single-file C++ benchmark.
pub fn build_cpp_command(source: &Path, output: &Path, opt_level: u8) -> Vec<String> {
    vec![
        BIN_CLANG.to_string(),
        CPP_STD_FLAG.to_string(),
        format!("-O{}", opt_level.min(3)),
        CPP_MARCH_NATIVE.to_string(),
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
    fn cpp_command_shape() {
        let src = PathBuf::from("/tmp/a.cpp");
        let out = PathBuf::from("/tmp/a");
        let cmd = build_cpp_command(&src, &out, 3);
        assert_eq!(cmd[0], BIN_CLANG);
        assert!(cmd.contains(&"-O3".to_string()));
        assert!(cmd.contains(&CPP_MARCH_NATIVE.to_string()));
    }
}
