//! Sample collection + descriptive statistics for benchmark runs.

use serde::Serialize;

use crate::error::msg;
use crate::error::BenchError;

/// Descriptive stats for a series of execution-time samples (ms).
///
/// `mean_user_ms` / `mean_system_ms` carry the hyperfine-style user
/// and kernel CPU averages when the host OS exposes them
/// ([`crate::process::time_command`]); `None` means the platform did
/// not provide per-child resource accounting. `peak_max_rss_kb` is
/// the **highest** peak resident-set size observed across all runs
/// of the variant — taking the max (not the mean) so the report
/// reflects the worst-case memory footprint, the figure most users
/// actually want to see.
#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub mean_ms: f64,
    pub median_ms: f64,
    pub stddev_ms: f64,
    pub min_ms: f64,
    pub max_ms: f64,
    pub samples_ms: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean_user_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean_system_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_max_rss_kb: Option<u64>,
}

impl Stats {
    /// Computes mean / median / population stddev / min / max from
    /// `samples_ms`. Errors with [`BenchError::NoSamples`] when empty.
    /// User and system means default to `None`; layer them in via
    /// [`Self::with_cpu_breakdown`].
    pub fn from_samples(samples_ms: Vec<f64>) -> Result<Self, BenchError> {
        if samples_ms.is_empty() {
            return Err(BenchError::NoSamples(msg::empty_sample_vector()));
        }
        let n = samples_ms.len() as f64;
        let mean = samples_ms.iter().sum::<f64>() / n;
        let variance = samples_ms.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n;
        let stddev = variance.sqrt();

        let mut sorted = samples_ms.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median = if sorted.len().is_multiple_of(2) {
            let mid = sorted.len() / 2;
            (sorted[mid - 1] + sorted[mid]) / 2.0
        } else {
            sorted[sorted.len() / 2]
        };
        let min = sorted[0];
        let max = sorted[sorted.len() - 1];

        Ok(Self {
            mean_ms: mean,
            median_ms: median,
            stddev_ms: stddev,
            min_ms: min,
            max_ms: max,
            samples_ms,
            mean_user_ms: None,
            mean_system_ms: None,
            peak_max_rss_kb: None,
        })
    }

    /// Attach user/system CPU breakdown computed from per-run samples.
    /// Slot stays `None` when no run reported a value (treated as
    /// missing data, not zero).
    pub fn with_cpu_breakdown(
        mut self,
        user_samples_ms: &[Option<f64>],
        system_samples_ms: &[Option<f64>],
    ) -> Self {
        self.mean_user_ms = mean_of_present(user_samples_ms);
        self.mean_system_ms = mean_of_present(system_samples_ms);
        self
    }

    /// Attach the **peak** resident-set size observed across the
    /// per-run samples. Max (not mean) because the user wants to see
    /// the worst-case footprint — averaging would hide a one-off
    /// blow-up. Slot stays `None` when no run reported a value.
    pub fn with_peak_rss(mut self, rss_samples_kb: &[Option<u64>]) -> Self {
        self.peak_max_rss_kb = max_of_present(rss_samples_kb);
        self
    }
}

fn mean_of_present(values: &[Option<f64>]) -> Option<f64> {
    let mut sum = 0.0;
    let mut count = 0u32;
    for x in values.iter().flatten() {
        sum += *x;
        count += 1;
    }
    if count == 0 {
        None
    } else {
        Some(sum / count as f64)
    }
}

fn max_of_present(values: &[Option<u64>]) -> Option<u64> {
    values.iter().flatten().copied().max()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn stats_basic_series() {
        let s = Stats::from_samples(vec![1.0, 2.0, 3.0, 4.0, 5.0]).expect("ok");
        assert!(approx(s.mean_ms, 3.0));
        assert!(approx(s.median_ms, 3.0));
        assert!(approx(s.min_ms, 1.0));
        assert!(approx(s.max_ms, 5.0));
        // Population stddev of 1..5 = sqrt(2)
        assert!(approx(s.stddev_ms, 2.0_f64.sqrt()));
    }

    #[test]
    fn stats_even_count_median_is_average() {
        let s = Stats::from_samples(vec![1.0, 2.0, 3.0, 4.0]).expect("ok");
        assert!(approx(s.median_ms, 2.5));
    }

    #[test]
    fn stats_singleton() {
        let s = Stats::from_samples(vec![42.0]).expect("ok");
        assert!(approx(s.mean_ms, 42.0));
        assert!(approx(s.stddev_ms, 0.0));
    }

    #[test]
    fn stats_rejects_empty() {
        assert!(Stats::from_samples(vec![]).is_err());
    }

    #[test]
    fn cpu_breakdown_averages_present_values() {
        let s = Stats::from_samples(vec![10.0, 20.0]).expect("ok");
        let s = s.with_cpu_breakdown(&[Some(8.0), Some(16.0)], &[Some(2.0), None]);
        assert!(approx(s.mean_user_ms.unwrap(), 12.0));
        assert!(approx(s.mean_system_ms.unwrap(), 2.0));
    }

    #[test]
    fn cpu_breakdown_none_when_all_missing() {
        let s = Stats::from_samples(vec![10.0]).expect("ok");
        let s = s.with_cpu_breakdown(&[None], &[None]);
        assert!(s.mean_user_ms.is_none());
        assert!(s.mean_system_ms.is_none());
    }
}
