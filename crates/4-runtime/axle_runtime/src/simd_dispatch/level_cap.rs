//! The `AXLE_SIMD_LEVEL` cap on the CPU level the startup probe records.
//!
//! The variable lowers the recorded level, never raises it: a level above the
//! host's would let the switch enter an `x86-64-v3` body on a CPU without AVX2.
//! An unset, unparsable or out-of-ladder value is no cap, not a refusal to
//! start — a tuning knob on a program that was going to run anyway.
//!
//! Read through the primed environment cache ([`crate::os_env`]): `prime` runs
//! from `os_thread::spawn` before a second thread exists, like every other
//! environment read in the runtime.

use axle_common::abi::runtime_env;

use crate::os_env;

/// The cap as one more than the ordinal it names, or `0` for no cap.
static CAP: os_env::Cached = os_env::Cached::new();

/// The highest ordinal the probe may record, or `None` when no cap is set.
pub(super) fn cap() -> Option<u8> {
    let held = CAP.decoded(runtime_env::SIMD_LEVEL_ENV, |raw| {
        parse(raw).map_or(0, |level| u64::from(level) + 1)
    });
    held.checked_sub(1)
        .and_then(|level| u8::try_from(level).ok())
}

/// Force the cap to be cached, so no later reader queries the environment.
pub(crate) fn prime() {
    let _ = cap();
}

/// What the variable means, apart from where it is read: tested without
/// writing to the process environment, which races every thread that reads it.
fn parse(raw: Option<&str>) -> Option<u8> {
    raw?.trim().parse::<u8>().ok()
}

#[cfg(test)]
mod tests {
    use crate::simd_dispatch::cpu_features::{CpuLevel, FmaUnit, HostSimd};

    use super::parse;

    /// Past the top of the ladder, and the largest the byte holds.
    const OUT_OF_LADDER: [&str; 3] = ["4", "9", "255"];

    /// The module's contract: a value naming no level lowers nothing, so the
    /// widest host keeps its level and its FMA unit.
    #[test]
    fn test_cap_out_of_ladder_value_leaves_the_widest_host_unlowered() {
        let widest = HostSimd {
            level: CpuLevel::V4,
            fma: FmaUnit::Fused,
        };
        for raw in OUT_OF_LADDER {
            assert_eq!(widest.capped(parse(Some(raw))), widest, "{raw}");
        }
    }

    #[test]
    fn test_parse_reads_a_level_and_ignores_the_rest() {
        assert_eq!(parse(Some("1")), Some(1));
        assert_eq!(parse(Some(" 2 ")), Some(2));
        assert_eq!(parse(Some("v3")), None);
        assert_eq!(parse(Some("-1")), None);
        assert_eq!(parse(None), None);
    }
}
