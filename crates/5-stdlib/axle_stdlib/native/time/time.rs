//! `std/time` — Instant / Duration arithmetic.
//!
//! Pure arithmetic over millis since the Unix epoch (i64). The
//! monotonic counter is process-anchored (only deltas matter).

use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_time_instantNow() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_time_instantPlusMillis(t: i64, ms: i64) -> i64 {
    t.saturating_add(ms)
}

#[axle_native]
fn __axle_stdlib_time_instantMinusMillis(t: i64, ms: i64) -> i64 {
    t.saturating_sub(ms)
}

#[axle_native]
fn __axle_stdlib_time_instantUntil(start: i64, end: i64) -> i64 {
    end.saturating_sub(start)
}

#[axle_native]
fn __axle_stdlib_time_durationFromSeconds(s: i64) -> i64 {
    s.saturating_mul(1_000)
}

#[axle_native]
fn __axle_stdlib_time_durationFromMinutes(m: i64) -> i64 {
    m.saturating_mul(60_000)
}

#[axle_native]
fn __axle_stdlib_time_durationFromHours(h: i64) -> i64 {
    h.saturating_mul(3_600_000)
}

#[axle_native]
fn __axle_stdlib_time_durationToSeconds(ms: i64) -> i64 {
    ms / 1_000
}

#[axle_native]
fn __axle_stdlib_time_durationToMinutes(ms: i64) -> i64 {
    ms / 60_000
}

#[axle_native]
fn __axle_stdlib_time_durationToHours(ms: i64) -> i64 {
    ms / 3_600_000
}

#[axle_native]
fn __axle_stdlib_time_monotonicNanos() -> i64 {
    use std::sync::OnceLock;
    static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
    let epoch = *EPOCH.get_or_init(std::time::Instant::now);
    let elapsed = std::time::Instant::now().saturating_duration_since(epoch);
    elapsed.as_nanos().min(i64::MAX as u128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_round_trip_seconds() {
        assert_eq!(__axle_stdlib_time_durationFromSeconds(5), 5_000);
        assert_eq!(__axle_stdlib_time_durationToSeconds(5_000), 5);
    }

    #[test]
    fn instant_arithmetic_is_saturating() {
        assert_eq!(__axle_stdlib_time_instantPlusMillis(i64::MAX, 1), i64::MAX);
        assert_eq!(__axle_stdlib_time_instantMinusMillis(i64::MIN, 1), i64::MIN);
    }

    #[test]
    fn until_returns_signed_delta() {
        assert_eq!(__axle_stdlib_time_instantUntil(100, 250), 150);
    }

    #[test]
    fn monotonic_is_non_regressing() {
        let a = __axle_stdlib_time_monotonicNanos();
        let b = __axle_stdlib_time_monotonicNanos();
        assert!(b >= a);
    }
}
