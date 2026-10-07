//! The `AXLE_VERBOSE` gate on the throw diagnostics.
//!
//! Entry: any throw path deciding whether to narrate itself on stderr.
//! Exit: one bool, stable for the life of the process.
//!
//! Its own module because the caching is a mechanism, not a step of the
//! throw bridge: the lookup happens once, the answer is read on every
//! native throw, and the reason it is an atomic rather than a lazy cell is
//! a link-edge argument that would sit oddly in the middle of
//! [`super::native_throw`]'s message marshalling.

use std::sync::atomic::{AtomicU8, Ordering};

use axle_common::abi::runtime_env;

use crate::os_env;

/// Not asked yet. Never an answer — the two states below are.
const UNKNOWN: u8 = 0;
const OFF: u8 = 1;
const ON: u8 = 2;

static STATE: AtomicU8 = AtomicU8::new(UNKNOWN);

/// `true` when `AXLE_VERBOSE` is set, whatever its value.
///
/// Cached, so the per-throw path is one relaxed load rather than a
/// process-wide environment lookup.
///
/// A plain atomic rather than a `OnceLock`: `std`'s once-cell reaches the
/// futex `Once`, and that is a link edge every compiled program follows —
/// the mechanism [`crate::os_env`] describes. Nothing is lost by dropping
/// the once-guarantee here, because two threads racing both read the same
/// environment and store the same answer: the lookup reads a variable no
/// part of this runtime writes, so a duplicated probe costs one query and
/// can produce no second value.
///
/// [`prime`] forces the answer to be cached, so no later reader queries the
/// environment.
pub(super) fn enabled() -> bool {
    read_or_probe()
}

/// Force the answer to be cached, so no later reader queries the environment.
///
/// Called from [`crate::os_thread::spawn`] before a second thread exists; the
/// reason is in [`crate::os_env`]'s header.
pub(crate) fn prime() {
    let _ = enabled();
}

/// The cached answer, or the one probe that fills the cache.
fn read_or_probe() -> bool {
    match STATE.load(Ordering::Relaxed) {
        ON => true,
        OFF => false,
        _ => {
            let on = os_env::is_set(runtime_env::VERBOSE_ENV);
            STATE.store(if on { ON } else { OFF }, Ordering::Relaxed);
            on
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer is stable across calls, and the cache carries a real
    /// state rather than staying `UNKNOWN` after the first read — which is
    /// what would make every later throw re-query the environment.
    #[test]
    fn test_verbose_gate_answers_the_same_way_twice_and_caches() {
        let first = enabled();
        assert_eq!(first, enabled(), "the gate must not change under a program");
        assert_ne!(
            STATE.load(Ordering::Relaxed),
            UNKNOWN,
            "the first read must leave a cached answer behind"
        );
    }
}
