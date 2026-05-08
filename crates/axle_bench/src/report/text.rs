//! Coloured terminal table formatter for [`super::BenchReport`].
//!
//! Split into three entry points (`format_header` / `format_variant_row`
//! / `format_footer`) so the CLI can stream rows to the terminal as
//! each variant finishes, instead of buffering a whole report.

use super::LangReport;
use crate::consts::{
    COL_COMPILE, COL_EXEC, COL_LANG, COL_OPT, COL_SIZE, COL_SYSTEM, COL_USER, MS_UNIT_SUFFIX,
    NA_PLACEHOLDER, OUTPUTS_DIVERGED_BANNER, REPORT_TITLE, WARNING_PREFIX,
};
use crate::meta::Snapshot;
use colored::Colorize;
use std::fmt::Write as _;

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

/// Trailing warnings + output-mismatch banner. Printed once after
/// the last variant row when streaming.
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
        Some(ms) => format!("{:>7.2}{}", ms, MS_UNIT_SUFFIX),
        None => NA_PLACEHOLDER.to_string(),
    }
}
