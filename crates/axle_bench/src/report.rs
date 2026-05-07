//! `BenchReport` — the structured result of a `axle bench` run.
//!
//! Two presentations: a coloured human-readable table and a stable JSON
//! schema (versioned via `schema_version`).

use crate::compare::Lang;
use crate::consts::{
    COL_COMPILE, COL_EXEC, COL_LANG, COL_OPT, COL_SIZE, COL_SYSTEM, COL_USER, NA_PLACEHOLDER,
    OUTPUTS_DIVERGED_BANNER, REPORT_TITLE, WARNING_PREFIX,
};
use crate::error::msg;
use crate::error::BenchError;
use crate::meta::Snapshot;
use crate::timing::Stats;
use colored::Colorize;
use serde::Serialize;
use std::fmt::Write as _;

#[derive(Debug, Clone, Serialize)]
pub struct LangReport {
    pub language: String,
    pub opt_level: u8,
    pub compile: Stats,
    pub exec: Stats,
    pub binary_size_bytes: u64,
    /// First-run stdout. Used both to validate cross-language outputs and
    /// to give the user something to inspect when a variant misbehaves.
    pub first_stdout: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    pub schema_version: u32,
    pub input: String,
    pub variants: Vec<LangReport>,
    /// `true` when every variant emitted byte-equal stdout (after CRLF→LF +
    /// trailing whitespace trim). `false` is a soft warning, not an error.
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

    /// Stable JSON form. `schema_version` lets external consumers gate.
    pub fn to_json(&self) -> Result<String, BenchError> {
        serde_json::to_string_pretty(self)
            .map_err(|e| BenchError::FlamegraphFailed(msg::json_serialize_failed(e)))
    }
}

/// Title + host info + table column header. Printed once before the
/// first variant row when streaming.
pub fn format_header(input: &str, meta: &Snapshot) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}  {}",
        REPORT_TITLE.bright_cyan().bold(),
        input.bright_white()
    );
    let _ = writeln!(
        out,
        "  host {} {}, {} CPUs, axle {}",
        meta.host_os, meta.host_arch, meta.cpu_count, meta.axle_version
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "  {:<8} {:<5} {:>14} {:>14} {:>10} {:>10} {:>10}",
        COL_LANG.bold(),
        COL_OPT.bold(),
        COL_COMPILE.bold(),
        COL_EXEC.bold(),
        COL_USER.bold(),
        COL_SYSTEM.bold(),
        COL_SIZE.bold(),
    );
    let _ = writeln!(
        out,
        "  {:-<8} {:-<5} {:->14} {:->14} {:->10} {:->10} {:->10}",
        "", "", "", "", "", "", ""
    );
    out
}

/// Single table row for one `(lang, opt)` variant.
pub fn format_variant_row(v: &LangReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "  {:<8} -O{:<3} {:>7.2} ± {:<5.2} {:>7.2} ± {:<5.2} {:>10} {:>10} {:>10}",
        v.language,
        v.opt_level,
        v.compile.mean_ms,
        v.compile.stddev_ms,
        v.exec.mean_ms,
        v.exec.stddev_ms,
        fmt_optional_ms(v.exec.mean_user_ms),
        fmt_optional_ms(v.exec.mean_system_ms),
        v.binary_size_bytes
    );
    out
}

/// Trailing warnings + output-mismatch banner. Printed once after the
/// last variant row when streaming.
pub fn format_footer(outputs_match: bool, warnings: &[String]) -> String {
    let mut out = String::new();
    if !outputs_match {
        let _ = writeln!(
            out,
            "\n  {} {}",
            WARNING_PREFIX.yellow().bold(),
            OUTPUTS_DIVERGED_BANNER
        );
    }
    for w in warnings {
        let _ = writeln!(out, "  {} {}", WARNING_PREFIX.yellow(), w);
    }
    out
}

fn fmt_optional_ms(v: Option<f64>) -> String {
    match v {
        Some(ms) => format!("{:>7.2}ms", ms),
        None => NA_PLACEHOLDER.to_string(),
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
