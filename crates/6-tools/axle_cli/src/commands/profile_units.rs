//! Profile report figures in the unit a reader can hold.
//!
//! Each formatter takes a raw measurement and answers a string; the thresholds
//! are where the unit changes, and a missing measurement is a dash.

/// A duration, in the unit a reader can hold: seconds past a second,
/// milliseconds below it.
pub(super) fn fmt_ms(ms: Option<f64>) -> String {
    match ms {
        None => "—".to_string(),
        Some(ms) if ms >= 1000.0 => format!("{:.2} s", ms / 1000.0),
        Some(ms) => format!("{:.0} ms", ms),
    }
}

/// A size, in the unit a reader can hold.
pub(super) fn fmt_kb(kb: Option<u64>) -> String {
    match kb {
        None => "—".to_string(),
        Some(kb) if kb >= 1024 * 1024 => format!("{:.2} GiB", kb as f64 / (1024.0 * 1024.0)),
        Some(kb) if kb >= 1024 => format!("{:.1} MiB", kb as f64 / 1024.0),
        Some(kb) => format!("{kb} KiB"),
    }
}

/// Nanoseconds in the unit a reader can hold.
pub(super) fn fmt_ns(ns: u64) -> String {
    if ns >= 1_000_000_000 {
        format!("{:.2} s", ns as f64 / 1e9)
    } else if ns >= 1_000_000 {
        format!("{:.0} ms", ns as f64 / 1e6)
    } else if ns >= 1_000 {
        format!("{:.0} µs", ns as f64 / 1e3)
    } else {
        format!("{ns} ns")
    }
}

/// Bytes in the unit a reader can hold.
pub(super) fn fmt_bytes(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= 1024 * MIB {
        format!("{:.2} GiB", bytes as f64 / (1024.0 * MIB as f64))
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::{fmt_kb, fmt_ms};

    #[test]
    fn test_fmt_ms_changes_unit_at_a_second() {
        assert_eq!(fmt_ms(Some(940.0)), "940 ms");
        assert_eq!(fmt_ms(Some(1500.0)), "1.50 s");
        assert_eq!(fmt_ms(None), "—");
    }

    #[test]
    fn test_fmt_kb_changes_unit_at_each_step() {
        assert_eq!(fmt_kb(Some(512)), "512 KiB");
        assert_eq!(fmt_kb(Some(2048)), "2.0 MiB");
        assert_eq!(fmt_kb(Some(3 * 1024 * 1024)), "3.00 GiB");
        assert_eq!(fmt_kb(None), "—");
    }
}
