//! `BenchReport` — the structured result of an `axle bench` run.
//!
//! Layout:
//! * `mod.rs` — [`LangReport`] / [`BenchReport`] data shapes and the
//!   top-level `to_text` / `to_json` API.
//! * `text.rs` — coloured terminal table formatter (header / row /
//!   footer split so the CLI can print the rows as they are ready).
//! * `compare.rs` — the `--baseline` verdict per opt level.
//! * `json.rs` — JSON serialiser (versioned via `schema_version`).

mod compare;
mod json;
pub mod text;

pub use compare::{compare_baseline, Comparison};
pub use text::{format_footer, format_header, format_variant_row};

use serde::Serialize;

use crate::error::BenchError;
use crate::meta::Snapshot;
use crate::stats::Stats;

#[derive(Debug, Clone, Serialize)]
pub struct LangReport {
    /// `axle`, `base` (the `--baseline` compiler), `cpp` or `rust`.
    pub language: String,
    pub opt_level: u8,
    /// `None` under `--no-compile-timing`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compile: Option<Stats>,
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
    /// The `--baseline` verdicts; empty without it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub comparisons: Vec<Comparison>,
    /// `true` when every variant emitted byte-equal stdout (after
    /// CRLF→LF + trailing whitespace trim). `false` is a soft
    /// warning, not an error.
    pub outputs_match: bool,
    pub warnings: Vec<String>,
    pub meta: Snapshot,
}

impl BenchReport {
    /// Pretty-printed coloured table for terminal display.
    /// Equivalent to [`format_header`], then [`format_variant_row`] for
    /// each variant, then [`format_footer`].
    pub fn to_text(&self) -> String {
        let mut out = format_header(&self.input, &self.meta);
        for v in &self.variants {
            out.push_str(&format_variant_row(v));
        }
        out.push_str(&format_footer(
            self.outputs_match,
            &self.comparisons,
            &self.warnings,
        ));
        out
    }

    /// Stable JSON form. `schema_version` lets external consumers
    /// gate.
    pub fn to_json(&self) -> Result<String, BenchError> {
        json::serialise(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::{LANG_AXLE, LANG_BASELINE};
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

    fn variant(language: &str, opt: u8, exec_ms: Vec<f64>, compile: bool) -> LangReport {
        LangReport {
            language: language.into(),
            opt_level: opt,
            compile: compile.then(|| Stats::from_samples(vec![100.0]).unwrap()),
            exec: Stats::from_samples(exec_ms).unwrap(),
            binary_size_bytes: 1024,
            first_stdout: "hello\n".into(),
        }
    }

    fn report(variants: Vec<LangReport>) -> BenchReport {
        BenchReport {
            schema_version: 2,
            input: "hello.axle".into(),
            comparisons: compare_baseline(&variants),
            variants,
            outputs_match: true,
            warnings: vec![],
            meta: dummy_snapshot(),
        }
    }

    #[test]
    fn test_json_roundtrip() {
        let json = report(vec![variant(LANG_AXLE, 3, vec![1.0, 2.0, 3.0], true)])
            .to_json()
            .expect("serialize");
        assert!(json.contains("\"schema_version\""));
        assert!(json.contains("\"axle\""));
        assert!(json.contains("\"mad_ms\""));
    }

    #[test]
    fn test_text_render_contains_lang_row() {
        let txt = report(vec![variant(LANG_AXLE, 2, vec![10.0, 11.0, 12.0], true)]).to_text();
        assert!(txt.contains("axle"));
        assert!(txt.contains("hello.axle"));
    }

    #[test]
    fn test_text_render_of_an_untimed_compile_keeps_the_row() {
        let txt = report(vec![variant(LANG_AXLE, 2, vec![10.0], false)]).to_text();
        assert!(txt.contains("n/a"));
    }

    #[test]
    fn test_compare_baseline_reads_a_real_speedup_as_significant() {
        let base: Vec<f64> = (0..30).map(|r| 100.0 + (r % 3) as f64).collect();
        let axle: Vec<f64> = base.iter().map(|x| x * 0.8).collect();
        let r = report(vec![
            variant(LANG_AXLE, 3, axle, true),
            variant(LANG_BASELINE, 3, base, true),
        ]);
        assert_eq!(r.comparisons.len(), 1);
        let c = &r.comparisons[0];
        assert!((c.ratio - 0.8).abs() < 1e-9);
        assert!(c.significant);
        assert!(r.to_text().contains("base"));
    }

    #[test]
    fn test_compare_baseline_is_empty_without_a_baseline() {
        let r = report(vec![variant(LANG_AXLE, 3, vec![1.0, 2.0], true)]);
        assert!(r.comparisons.is_empty());
    }
}
