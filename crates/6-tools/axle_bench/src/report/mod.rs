//! `BenchReport` — the structured result of an `axle bench` run.
//!
//! Layout:
//! * `mod.rs` — [`LangReport`] / [`BenchReport`] data shapes,
//!   [`make_lang_report`] convenience, and the top-level
//!   `to_text` / `to_json` API.
//! * `text.rs` — coloured terminal table formatter (header / row /
//!   footer split so the CLI can stream rows live).
//! * `json.rs` — JSON serialiser (versioned via `schema_version`).

mod json;
pub mod text;

use serde::Serialize;

use crate::error::BenchError;
use crate::lang::Lang;
use crate::meta::Snapshot;
use crate::stats::Stats;

pub use text::{format_footer, format_header, format_variant_row};

#[derive(Debug, Clone, Serialize)]
pub struct LangReport {
    pub language: String,
    pub opt_level: u8,
    pub compile: Stats,
    pub exec: Stats,
    pub binary_size_bytes: u64,
    /// First-run stdout. Used both to validate cross-language outputs
    /// and to give the user something to inspect when a variant
    /// misbehaves.
    pub first_stdout: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    pub schema_version: u32,
    pub input: String,
    pub variants: Vec<LangReport>,
    /// `true` when every variant emitted byte-equal stdout (after
    /// CRLF→LF + trailing whitespace trim). `false` is a soft
    /// warning, not an error.
    pub outputs_match: bool,
    pub warnings: Vec<String>,
    pub meta: Snapshot,
}

impl BenchReport {
    /// Pretty-printed coloured table for terminal display.
    /// Equivalent to streaming [`format_header`] / [`format_variant_row`]
    /// for each variant and finally [`format_footer`].
    pub fn to_text(&self) -> String {
        let mut out = format_header(&self.input, &self.meta);
        for v in &self.variants {
            out.push_str(&format_variant_row(v));
        }
        out.push_str(&format_footer(self.outputs_match, &self.warnings));
        out
    }

    /// Stable JSON form. `schema_version` lets external consumers
    /// gate.
    pub fn to_json(&self) -> Result<String, BenchError> {
        json::serialise(self)
    }
}

/// Convenience: build a `LangReport` for a single variant.
pub fn make_lang_report(
    lang: Lang,
    opt_level: u8,
    compile: Stats,
    exec: Stats,
    binary_size_bytes: u64,
    first_stdout: String,
) -> LangReport {
    LangReport {
        language: lang.as_str().to_string(),
        opt_level,
        compile,
        exec,
        binary_size_bytes,
        first_stdout,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::{Snapshot, ToolVersions};

    fn dummy_snapshot() -> Snapshot {
        Snapshot {
            axle_version: "0.1.0".into(),
            host_os: "linux".into(),
            host_arch: "x86_64".into(),
            cpu_count: 4,
            timestamp_unix: 0,
            tools: ToolVersions {
                clang: None,
                rustc: None,
            },
        }
    }

    #[test]
    fn json_roundtrip() {
        let stats = Stats::from_samples(vec![1.0, 2.0, 3.0]).unwrap();
        let report = BenchReport {
            schema_version: 1,
            input: "hello.axle".into(),
            variants: vec![make_lang_report(
                Lang::Axle,
                3,
                stats.clone(),
                stats,
                1024,
                "hello\n".into(),
            )],
            outputs_match: true,
            warnings: vec![],
            meta: dummy_snapshot(),
        };
        let json = report.to_json().expect("serialize");
        assert!(json.contains("\"schema_version\""));
        assert!(json.contains("\"axle\""));
    }

    #[test]
    fn text_render_contains_lang_row() {
        let stats = Stats::from_samples(vec![10.0, 11.0, 12.0]).unwrap();
        let report = BenchReport {
            schema_version: 1,
            input: "hello.axle".into(),
            variants: vec![make_lang_report(
                Lang::Axle,
                2,
                stats.clone(),
                stats,
                42,
                String::new(),
            )],
            outputs_match: true,
            warnings: vec![],
            meta: dummy_snapshot(),
        };
        let txt = report.to_text();
        assert!(txt.contains("axle"));
        assert!(txt.contains("hello.axle"));
    }
}
