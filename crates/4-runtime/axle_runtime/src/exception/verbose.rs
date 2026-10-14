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

use axle_common::abi::runtime_env;

use crate::os_env;

/// The cached presence of `AXLE_VERBOSE`. A `static` of the seam's own cache
/// type: the reason it is an atomic and not a once-cell is the link-edge
/// argument in [`crate::os_env`]'s header.
static GATE: os_env::Cached = os_env::Cached::new();

/// `true` when `AXLE_VERBOSE` is set, whatever its value.
///
/// Cached, so the per-throw path is one relaxed load rather than a
/// process-wide environment lookup. [`prime`] fills the cache, so no later
/// reader queries the environment.
pub(super) fn enabled() -> bool {
    GATE.is_set(runtime_env::VERBOSE_ENV)
}

/// Force the answer to be cached, so no later reader queries the environment.
///
/// Called from [`crate::os_thread::spawn`] before a second thread exists; the
/// reason is in [`crate::os_env`]'s header.
pub(crate) fn prime() {
    let _ = enabled();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer is stable across calls, and the cache carries a real
    /// answer after the first read — which is what would make every later
    /// throw re-query the environment if it did not.
    #[test]
    fn test_verbose_gate_answers_the_same_way_twice_and_caches() {
        let first = enabled();
        assert_eq!(first, enabled(), "the gate must not change under a program");
        assert!(
            GATE.is_filled(),
            "the first read must leave a cached answer behind"
        );
    }
}
