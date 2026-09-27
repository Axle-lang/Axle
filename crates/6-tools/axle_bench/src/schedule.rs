//! The order measurements are taken in — interleaved, never one variant
//! after another.
//!
//! A machine drifts while it is measured: the CPU leaves or enters a boost
//! state, heats and throttles, a background process wakes, a cache warms.
//! Measured variant after variant, the whole drift lands on whichever
//! variant ran during it and reads as a performance difference that does
//! not exist. Measured in rounds — every variant once per round — the drift
//! is spread over all of them. The start of each round rotates by one, so no
//! variant always runs first (after an idle gap) or always right after the
//! same neighbour.
//!
//! Pure scheduling: what a measurement *is* stays the caller's closure, so
//! the order is testable without spawning anything.

/// The variant indices of round `round`, for `count` variants: `0..count`
/// rotated left by `round`.
pub fn round_order(count: usize, round: usize) -> impl Iterator<Item = usize> {
    let start = if count == 0 { 0 } else { round % count };
    (0..count).map(move |i| (start + i) % count)
}

/// Whether a variant still takes part in the rounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Measured in every remaining round.
    Active,
    /// Dropped after a failure; the remaining rounds skip it.
    Dropped,
}

/// Run `rounds` interleaved rounds over the variants `standing` holds, calling
/// `measure` once per active variant per round, in [`round_order`]. `measure`
/// answers whether the variant stays in: a variant it drops is skipped from
/// then on, and the others carry on. `on_round` hears each finished round.
pub fn run_rounds<E>(
    rounds: u32,
    standing: &mut [Standing],
    mut measure: impl FnMut(usize, u32) -> Result<Standing, E>,
    mut on_round: impl FnMut(u32),
) -> Result<(), E> {
    for round in 0..rounds {
        for v in round_order(standing.len(), round as usize) {
            if standing[v] == Standing::Dropped {
                continue;
            }
            standing[v] = measure(v, round)?;
        }
        on_round(round + 1);
    }
    Ok(())
}

/// How many measured rounds fit a `--min-seconds` budget, from the warmup
/// medians of the variants still measured.
///
/// The budget is **per variant**: `budget` seconds for each, so the whole
/// measurement lasts about `budget × variants`. A round costs the sum of the variants' medians,
/// hence `rounds = budget × variants / Σ medians` — clamped to
/// `[floor, cap]`. A median below `0.1 ms` is read as `0.1 ms`, so a
/// near-zero estimate cannot demand an absurd count before the clamp.
pub fn rounds_for_budget(budget_s: f64, warmup_medians_ms: &[f64], floor: u32, cap: u32) -> u32 {
    if warmup_medians_ms.is_empty() {
        return floor;
    }
    let per_round_ms: f64 = warmup_medians_ms.iter().map(|m| m.max(0.1)).sum();
    let wanted = (budget_s * 1000.0 * warmup_medians_ms.len() as f64 / per_round_ms).ceil();
    (wanted.min(f64::from(cap)) as u32).clamp(floor, cap.max(floor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_round_order_rotates_the_start_each_round() {
        let rounds: Vec<Vec<usize>> = (0..4).map(|r| round_order(3, r).collect()).collect();
        assert_eq!(
            rounds,
            vec![vec![0, 1, 2], vec![1, 2, 0], vec![2, 0, 1], vec![0, 1, 2]]
        );
    }

    #[test]
    fn test_round_order_of_no_variant_is_empty() {
        assert_eq!(round_order(0, 5).count(), 0);
    }

    #[test]
    fn test_run_rounds_interleaves_instead_of_running_a_variant_to_completion() {
        let mut seen = Vec::new();
        let mut standing = vec![Standing::Active; 2];
        run_rounds::<()>(
            3,
            &mut standing,
            |v, _| {
                seen.push(v);
                Ok(Standing::Active)
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(seen, vec![0, 1, 1, 0, 0, 1]);
    }

    #[test]
    fn test_run_rounds_skips_a_dropped_variant_and_keeps_the_others() {
        let mut seen = Vec::new();
        let mut standing = vec![Standing::Active; 3];
        run_rounds::<()>(
            3,
            &mut standing,
            |v, _| {
                seen.push(v);
                Ok(if v == 1 {
                    Standing::Dropped
                } else {
                    Standing::Active
                })
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(seen, vec![0, 1, 2, 2, 0, 2, 0]);
        assert_eq!(standing[1], Standing::Dropped);
    }

    #[test]
    fn test_run_rounds_stops_on_an_error() {
        let mut standing = vec![Standing::Active; 2];
        let mut rounds_done = 0;
        let r = run_rounds(
            5,
            &mut standing,
            |v, round| {
                if round == 1 && v == 1 {
                    Err("boom")
                } else {
                    Ok(Standing::Active)
                }
            },
            |n| rounds_done = n,
        );
        assert_eq!(r, Err("boom"));
        assert_eq!(rounds_done, 1);
    }

    #[test]
    fn test_rounds_for_budget_keeps_the_total_of_the_per_variant_budget() {
        // Two variants of 10 ms each, 1 s per variant: 2 s in all, 20 ms a
        // round, so 100 rounds.
        assert_eq!(rounds_for_budget(1.0, &[10.0, 10.0], 5, 5000), 100);
    }

    #[test]
    fn test_rounds_for_budget_is_clamped_to_floor_and_cap() {
        assert_eq!(rounds_for_budget(1.0, &[5000.0], 10, 5000), 10);
        assert_eq!(rounds_for_budget(30.0, &[0.001], 10, 5000), 5000);
        assert_eq!(rounds_for_budget(30.0, &[], 7, 5000), 7);
    }
}
