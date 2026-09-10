//! Per-language descriptors and command-builders.
//!
//! Layout:
//! * `mod.rs` — [`Lang`] enum, parsing of the `--compare` list, and
//!   the small `probe_compiler` helper.
//! * `axle.rs` / `cpp.rs` / `rust.rs` — one module per supported
//!   language with the `build_*_command` factory that produces the
//!   argv vector the runner / profiler hand to `Command::args`.

pub mod axle;
pub mod cpp;
pub mod rust;

use std::process::Command;
use std::str::FromStr;

use serde::Serialize;

use crate::consts::{
    EXT_AXLE, EXT_CPP, EXT_RUST, FLAG_VERSION, LANG_ALIASES_CPP, LANG_ALIASES_RUST, LANG_AXLE,
    LANG_CPP, LANG_RUST,
};
use crate::error::msg;
use crate::error::BenchError;

pub use axle::build_axle_build_command;
pub use cpp::build_cpp_command;
pub use rust::build_rust_command;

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

/// Probe whether `name --version` runs cleanly. Returns the trimmed
/// first line of stdout when available, `None` otherwise.
pub fn probe_compiler(name: &str) -> Option<String> {
    let output = Command::new(name).arg(FLAG_VERSION).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout);
    Some(s.lines().next().unwrap_or("").trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
