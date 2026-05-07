//! Multi-language comparison helpers: build commands for clang++ / rustc
//! and probe whether the compilers are reachable from `PATH`.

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
            Lang::Axle => "axle",
            Lang::Cpp => "cpp",
            Lang::Rust => "rust",
        }
    }

    /// Sibling source extension expected next to the `.axle` input.
    pub fn source_extension(self) -> &'static str {
        match self {
            Lang::Axle => "axle",
            Lang::Cpp => "cpp",
            Lang::Rust => "rs",
        }
    }
}

impl FromStr for Lang {
    type Err = BenchError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "axle" => Ok(Lang::Axle),
            "cpp" | "c++" | "cxx" => Ok(Lang::Cpp),
            "rust" | "rs" => Ok(Lang::Rust),
            other => Err(BenchError::UnknownLang(other.to_string())),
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
            return Err(BenchError::UnknownLang(
                "axle (the baseline is always measured — pass only cpp/rust)".to_string(),
            ));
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
        "clang++".to_string(),
        "-std=c++20".to_string(),
        format!("-O{}", opt_level.min(3)),
        "-march=native".to_string(),
        source.display().to_string(),
        "-o".to_string(),
        output.display().to_string(),
    ]
}

/// Build the `rustc` invocation for a single-file Rust benchmark.
pub fn build_rust_command(source: &Path, output: &Path, opt_level: u8) -> Vec<String> {
    vec![
        "rustc".to_string(),
        "--edition=2021".to_string(),
        "-C".to_string(),
        format!("opt-level={}", opt_level.min(3)),
        "-C".to_string(),
        "target-cpu=native".to_string(),
        source.display().to_string(),
        "-o".to_string(),
        output.display().to_string(),
    ]
}

/// Probe whether `name --version` runs cleanly. Returns the trimmed first
/// line of stdout when available, `None` otherwise.
pub fn probe_compiler(name: &str) -> Option<String> {
    let output = Command::new(name).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout);
    Some(s.lines().next().unwrap_or("").trim().to_string())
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
        assert_eq!(cmd[0], "clang++");
        assert!(cmd.contains(&"-O3".to_string()));
        assert!(cmd.contains(&"-march=native".to_string()));
    }

    #[test]
    fn rust_command_shape() {
        let src = PathBuf::from("/tmp/a.rs");
        let out = PathBuf::from("/tmp/a");
        let cmd = build_rust_command(&src, &out, 2);
        assert_eq!(cmd[0], "rustc");
        assert!(cmd.iter().any(|a| a == "opt-level=2"));
    }
}
