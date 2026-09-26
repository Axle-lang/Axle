//! The `--baseline` verdict: how the compiler under test compares with the
//! baseline compiler on the same program, at each opt level.
//!
//! Both variants were measured in the same rounds, so their samples pair by
//! round index; the ratio is the median of the per-round ratios, and its
//! 95 % interval says whether the difference is real. An interval that
//! contains 1 is **not significant**: the measurements cannot tell the two
//! compilers apart, whatever the point ratio reads.

use serde::Serialize;

use super::LangReport;
use crate::consts::{LANG_AXLE, LANG_BASELINE};
use crate::resample::{paired_ratio_interval, paired_ratios, Interval};
use crate::stats::median;

/// The compiler under test against the baseline, at one opt level.
#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    /// The opt level both variants were built at.
    pub opt_level: u8,
    /// Median per-round `exec(axle) / exec(base)`: below 1, the compiler under
    /// test produced the faster program.
    pub ratio: f64,
    /// The 95 % bootstrap interval around `ratio`, when one could be drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci95: Option<Interval>,
    /// `false` when the interval contains 1 (or could not be computed).
    pub significant: bool,
}

/// One [`Comparison`] per opt level at which both the Axle variant and the
/// baseline variant were measured; empty without `--baseline`.
pub fn compare_baseline(variants: &[LangReport]) -> Vec<Comparison> {
    let find = |label: &str, opt: u8| {
        variants
            .iter()
            .find(|v| v.language == label && v.opt_level == opt)
    };
    variants
        .iter()
        .filter(|v| v.language == LANG_AXLE)
        .filter_map(|axle| {
            let base = find(LANG_BASELINE, axle.opt_level)?;
            let (a, b) = (&axle.exec.samples_ms, &base.exec.samples_ms);
            let ratio = median(&paired_ratios(a, b))?;
            let ci95 = paired_ratio_interval(a, b);
            Some(Comparison {
                opt_level: axle.opt_level,
                ratio,
                ci95,
                significant: ci95.is_some_and(|i| !i.contains(1.0)),
            })
        })
        .collect()
}
