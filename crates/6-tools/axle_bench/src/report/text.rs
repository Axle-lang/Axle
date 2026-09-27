//! Coloured terminal table formatter for [`super::BenchReport`].
//!
//! Split into three entry points (`format_header` / `format_variant_row`
//! / `format_footer`) so the CLI can stream rows to the terminal as
//! each variant finishes, instead of buffering a whole report.

use std::fmt::Write as _;

use colored::Colorize;

use super::{Comparison, LangReport};
use crate::consts::{
    CI_LABEL, COL_COMPILE, COL_EXEC, COL_LANG, COL_MAX_RAM, COL_OPT, COL_SIZE, COL_SYSTEM,
    COL_USER, LANG_AXLE, LANG_BASELINE, MS_UNIT_SUFFIX, NA_PLACEHOLDER, NOT_SIGNIFICANT,
    OUTPUTS_DIVERGED_BANNER, REPORT_TITLE, VERSUS, WARNING_PREFIX,
};
use crate::meta::Snapshot;
use crate::stats::Stats;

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
        "  {:<8} {:<5} {:>14} {:>14} {:>10} {:>10} {:>11} {:>10}",
        COL_LANG.bold(),
        COL_OPT.bold(),
        COL_COMPILE.bold(),
        COL_EXEC.bold(),
        COL_USER.bold(),
        COL_SYSTEM.bold(),
        COL_MAX_RAM.bold(),
        COL_SIZE.bold(),
    );
    let _ = writeln!(
        out,
        "  {:-<8} {:-<5} {:->14} {:->14} {:->10} {:->10} {:->11} {:->10}",
        "", "", "", "", "", "", "", ""
    );
    out
}

/// Single table row for one `(lang, opt)` variant.
///
/// A time is its median ± its median absolute deviation: the figures an
/// interrupted run or two cannot move, where a mean ± standard deviation
/// would carry them.
pub fn format_variant_row(v: &LangReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "  {:<8} -O{:<3} {} {} {:>10} {:>10} {:>11} {:>10}",
        v.language,
        v.opt_level,
        fmt_spread(v.compile.as_ref()),
        fmt_spread(Some(&v.exec)),
        fmt_optional_ms(v.exec.mean_user_ms),
        fmt_optional_ms(v.exec.mean_system_ms),
        fmt_optional_kb(v.exec.peak_max_rss_kb),
        v.binary_size_bytes
    );
    out
}

/// `median ± MAD` in the time columns' fixed width, or the placeholder in the
/// same width when the time was not measured.
fn fmt_spread(stats: Option<&Stats>) -> String {
    match stats {
        Some(s) => format!("{:>7.2} ± {:<5.2}", s.median_ms, s.mad_ms),
        None => format!("{:>7}   {:<5}", NA_PLACEHOLDER.trim(), ""),
    }
}

/// Trailing verdicts, warnings and output-mismatch banner. Printed once after
/// the last variant row.
pub fn format_footer(
    outputs_match: bool,
    comparisons: &[Comparison],
    warnings: &[String],
) -> String {
    let mut out = String::new();
    if !comparisons.is_empty() {
        let _ = writeln!(out);
    }
    for c in comparisons {
        let interval = c.ci95.map_or_else(String::new, |i| {
            format!(" ({CI_LABEL} {:.3}–{:.3})", i.low, i.high)
        });
        let verdict = if c.significant {
            String::new()
        } else {
            format!(" {}", NOT_SIGNIFICANT.dimmed())
        };
        let _ = writeln!(
            out,
            "  {LANG_AXLE} -O{} {VERSUS} {LANG_BASELINE}: {}{interval}{verdict}",
            c.opt_level,
            format!("{:.3}×", c.ratio).bold(),
        );
    }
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

/// Format peak RSS (in KB) using the most readable unit. Cuts at
/// `MiB` for any value ≥ 1024 KiB so the column width stays
/// stable across a benchmark sweep that mixes sub-MiB compile-time
/// peaks with multi-GiB exec peaks.
fn fmt_optional_kb(v: Option<u64>) -> String {
    match v {
        Some(kb) if kb >= 1024 * 1024 => {
            // ≥ 1 GiB — three-decimal MiB would be silly, switch to GiB.
            let gib = kb as f64 / (1024.0 * 1024.0);
            format!("{:>7.2} GiB", gib)
        }
        Some(kb) if kb >= 1024 => {
            let mib = kb as f64 / 1024.0;
            format!("{:>7.1} MiB", mib)
        }
        Some(kb) => format!("{:>7} KiB", kb),
        None => NA_PLACEHOLDER.to_string(),
    }
}
