//! Bootstrap confidence intervals — how far a measured statistic can be
//! trusted, from the samples alone.
//!
//! Timings are not normally distributed: they are floored by the program's
//! true cost and have a long tail of interruptions, so a `mean ± k·σ`
//! interval says little. The bootstrap makes no such assumption: it redraws
//! the samples with replacement many times, recomputes the statistic each
//! time, and reads the interval off the spread of the results.
//!
//! The generator has a fixed seed: two reports over the same samples give the
//! same interval, so a difference between two runs of `axle bench` is a
//! difference in the measurements, never in the dice.

use crate::stats::median;

/// How many redraws an interval is read from.
pub const RESAMPLES: usize = 2000;

/// Seed of the redraw generator — any fixed value; fixing it is the point.
const SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// A two-sided 95 % interval.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Interval {
    /// The lower bound.
    pub low: f64,
    /// The upper bound.
    pub high: f64,
}

impl Interval {
    /// Whether `value` lies inside the interval.
    pub fn contains(self, value: f64) -> bool {
        self.low <= value && value <= self.high
    }
}

/// xorshift64 — small, fast and deterministic, which is all a redraw needs.
struct Redraw(u64);

impl Redraw {
    fn index(&mut self, len: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % len as u64) as usize
    }
}

/// The 95 % interval of `statistic` over redraws of `len` indices: each redraw
/// picks `len` indices with replacement and hands them to `statistic`.
///
/// `None` when there is nothing to redraw or when no redraw yields a value.
fn interval_of(len: usize, mut statistic: impl FnMut(&[usize]) -> Option<f64>) -> Option<Interval> {
    if len == 0 {
        return None;
    }
    let mut redraw = Redraw(SEED);
    let mut picks = vec![0usize; len];
    let mut values = Vec::with_capacity(RESAMPLES);
    for _ in 0..RESAMPLES {
        for p in picks.iter_mut() {
            *p = redraw.index(len);
        }
        if let Some(v) = statistic(&picks) {
            values.push(v);
        }
    }
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let at = |q: f64| values[((values.len() - 1) as f64 * q).round() as usize];
    Some(Interval {
        low: at(0.025),
        high: at(0.975),
    })
}

/// The 95 % interval of the median of `samples`.
pub fn median_interval(samples: &[f64]) -> Option<Interval> {
    let mut drawn = Vec::with_capacity(samples.len());
    interval_of(samples.len(), |picks| {
        drawn.clear();
        drawn.extend(picks.iter().map(|&i| samples[i]));
        median(&drawn)
    })
}

/// The per-round ratios `a[i] / b[i]`: `a[i]` and `b[i]` were measured in the
/// same round, so they share its drift, and dividing within the round cancels
/// it — which is what lets a ratio between two variants be tighter than either
/// one's own spread. A round where `b` measured zero is left out.
///
/// `a` and `b` hold one sample per round each; the shorter length bounds the
/// rounds used.
pub fn paired_ratios(a: &[f64], b: &[f64]) -> Vec<f64> {
    a.iter()
        .zip(b)
        .filter(|&(_, &d)| d > 0.0)
        .map(|(&n, &d)| n / d)
        .collect()
}

/// The 95 % interval of the median per-round ratio `a / b`
/// ([`paired_ratios`]).
pub fn paired_ratio_interval(a: &[f64], b: &[f64]) -> Option<Interval> {
    median_interval(&paired_ratios(a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_median_interval_brackets_the_median_and_is_reproducible() {
        let samples: Vec<f64> = (0..50).map(|i| 10.0 + (i % 7) as f64).collect();
        let a = median_interval(&samples).unwrap();
        let b = median_interval(&samples).unwrap();
        assert_eq!(a, b, "a fixed seed gives the same interval twice");
        assert!(a.contains(median(&samples).unwrap()));
        assert!(a.low <= a.high);
    }

    #[test]
    fn test_median_interval_of_identical_samples_is_a_point() {
        let i = median_interval(&[5.0; 20]).unwrap();
        assert_eq!((i.low, i.high), (5.0, 5.0));
    }

    #[test]
    fn test_median_interval_of_nothing_is_none() {
        assert!(median_interval(&[]).is_none());
    }

    #[test]
    fn test_paired_ratio_interval_sees_through_a_shared_drift() {
        // Both variants drift upward together, round after round; `a` is
        // always 10 % faster than `b` in the same round. Unpaired, the drift
        // would swamp the difference; paired, the ratio is exactly 0.9.
        let b: Vec<f64> = (0..40).map(|r| 100.0 + 3.0 * r as f64).collect();
        let a: Vec<f64> = b.iter().map(|x| x * 0.9).collect();
        let i = paired_ratio_interval(&a, &b).unwrap();
        assert!(
            (i.low - 0.9).abs() < 1e-9 && (i.high - 0.9).abs() < 1e-9,
            "{i:?}"
        );
        assert!(!i.contains(1.0));
    }

    #[test]
    fn test_paired_ratio_interval_of_equal_variants_contains_one() {
        let b: Vec<f64> = (0..40).map(|r| 100.0 + (r % 5) as f64).collect();
        let a: Vec<f64> = (0..40).map(|r| 100.0 + ((r + 2) % 5) as f64).collect();
        assert!(paired_ratio_interval(&a, &b).unwrap().contains(1.0));
    }
}
