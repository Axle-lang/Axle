//! Multi-language comparison helpers: build commands for clang++ / rustc
//! and probe whether the compilers are reachable from `PATH`.

use crate::consts::{
    AXLE_SUBCMD_BUILD, BIN_CLANG, BIN_RUSTC, CPP_MARCH_NATIVE, CPP_STD_FLAG, EXT_AXLE, EXT_CPP,
    EXT_RUST, FLAG_OUTPUT_SHORT, FLAG_VERSION, LANG_ALIASES_CPP, LANG_ALIASES_RUST, LANG_AXLE,
    LANG_CPP, LANG_RUST, RUST_EDITION_FLAG, RUST_OPT_C, RUST_TARGET_CPU_NATIVE,
};
use crate::error::msg;
use crate::error::BenchError;
use serde::Serialize;
use std::path::Path;
use std::process::Command;
use std::str::FromStr;

/// Languages eligible for `axle bench --compare ...`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Lang {
    Axle,
    Cpp,
    Rust,
}

impl Lang {
    pub fn as_str(self) -> &'static str {
        match self {
            Lang::Axle => LANG_AXLE,
            Lang::Cpp => LANG_CPP,
            Lang::Rust => LANG_RUST,
        }
    }

    /// Sibling source extension expected next to the `.axle` input.
    pub fn source_extension(self) -> &'static str {
        match self {
            Lang::Axle => EXT_AXLE,
            Lang::Cpp => EXT_CPP,
            Lang::Rust => EXT_RUST,
        }
    }
}

impl FromStr for Lang {
    type Err = BenchError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let lower = s.trim().to_ascii_lowercase();
        if lower == LANG_AXLE {
            Ok(Lang::Axle)
        } else if LANG_ALIASES_CPP.contains(&lower.as_str()) {
            Ok(Lang::Cpp)
        } else if LANG_ALIASES_RUST.contains(&lower.as_str()) {
            Ok(Lang::Rust)
        } else {
            Err(BenchError::UnknownLang(lower))
        }
    }
}

/// Parse a comma-separated list ("cpp,rust") into a deduplicated
/// `Vec<Lang>`. `axle` is rejected: comparing Axle against itself is
/// the no-op the rest of the pipeline already runs.
pub fn parse_compare_list(raw: &str) -> Result<Vec<Lang>, BenchError> {
    let mut out = Vec::new();
    for token in raw.split(',') {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lang = Lang::from_str(trimmed)?;
        if matches!(lang, Lang::Axle) {
            return Err(BenchError::UnknownLang(msg::compare_axle_rejected()));
        }
        if !out.contains(&lang) {
            out.push(lang);
        }
    }
    Ok(out)
}

/// Build the `clang++` invocation for a single-file C++ benchmark.
///
/// Mirrors the `O0..O3` levels the Axle CLI accepts (mapped to `-O0..-O3`).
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

/// Build the `rustc` invocation for a single-file Rust benchmark.
pub fn build_rust_command(source: &Path, output: &Path, opt_level: u8) -> Vec<String> {
    vec![
        BIN_RUSTC.to_string(),
        RUST_EDITION_FLAG.to_string(),
        RUST_OPT_C.to_string(),
        format!("opt-level={}", opt_level.min(3)),
        RUST_OPT_C.to_string(),
        RUST_TARGET_CPU_NATIVE.to_string(),
        source.display().to_string(),
        FLAG_OUTPUT_SHORT.to_string(),
        output.display().to_string(),
    ]
}

/// Probe whether `name --version` runs cleanly. Returns the trimmed first
/// line of stdout when available, `None` otherwise.
pub fn probe_compiler(name: &str) -> Option<String> {
    let output = Command::new(name).arg(FLAG_VERSION).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout);
    Some(s.lines().next().unwrap_or("").trim().to_string())
}

/// Build the `axle build <input> -O <n> -o <output>` command line for
/// the runner / profiler subprocess. Centralised so the subcommand /
/// flag tokens live in [`crate::consts`] rather than spread across
/// `runner.rs` and `profile.rs`.
pub(crate) fn build_axle_build_command(
    axle_bin: &Path,
    input: &Path,
    output: &Path,
    opt_level: u8,
) -> Vec<String> {
    use crate::consts::FLAG_OPT_SHORT;
    vec![
        axle_bin.display().to_string(),
        AXLE_SUBCMD_BUILD.to_string(),
        input.display().to_string(),
        FLAG_OPT_SHORT.to_string(),
        opt_level.min(3).to_string(),
        FLAG_OUTPUT_SHORT.to_string(),
        output.display().to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn parse_compare_basic() {
        let langs = parse_compare_list("cpp,rust").expect("ok");
        assert_eq!(langs, vec![Lang::Cpp, Lang::Rust]);
    }

    #[test]
    fn parse_compare_dedupes_and_trims() {
        let langs = parse_compare_list(" cpp , Cpp , rust ").expect("ok");
        assert_eq!(langs, vec![Lang::Cpp, Lang::Rust]);
    }

    #[test]
    fn parse_compare_rejects_unknown() {
        assert!(parse_compare_list("go").is_err());
    }

    #[test]
    fn parse_compare_rejects_axle() {
        assert!(parse_compare_list("cpp,axle").is_err());
    }

    #[test]
    fn cpp_command_shape() {
        let src = PathBuf::from("/tmp/a.cpp");
        let out = PathBuf::from("/tmp/a");
        let cmd = build_cpp_command(&src, &out, 3);
        assert_eq!(cmd[0], BIN_CLANG);
        assert!(cmd.contains(&"-O3".to_string()));
        assert!(cmd.contains(&CPP_MARCH_NATIVE.to_string()));
    }

    #[test]
    fn rust_command_shape() {
        let src = PathBuf::from("/tmp/a.rs");
        let out = PathBuf::from("/tmp/a");
        let cmd = build_rust_command(&src, &out, 2);
        assert_eq!(cmd[0], BIN_RUSTC);
        assert!(cmd.iter().any(|a| a == "opt-level=2"));
    }

    #[test]
    fn axle_build_command_shape() {
        use crate::consts::FLAG_OPT_SHORT;
        let bin = PathBuf::from("/usr/local/bin/axle");
        let input = PathBuf::from("/tmp/hello.axle");
        let output = PathBuf::from("/tmp/hello");
        let cmd = build_axle_build_command(&bin, &input, &output, 2);
        assert_eq!(cmd[1], AXLE_SUBCMD_BUILD);
        assert!(cmd.iter().any(|a| a == FLAG_OPT_SHORT));
        assert!(cmd.iter().any(|a| a == "2"));
        assert!(cmd.iter().any(|a| a == FLAG_OUTPUT_SHORT));
    }
}
