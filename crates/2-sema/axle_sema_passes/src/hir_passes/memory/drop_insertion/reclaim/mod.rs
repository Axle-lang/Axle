//! Releasing the value a reassignment supersedes: owned locals (flow-insensitive
//! floor and flow-sensitive refinement), `Shared<T>` locals, string accumulators, and
//! the re-pointing of names at a backing when `a = c` moves one name.
//!
//! Entry: a `s = V` store the walker reaches. Exit: the release of the value the
//! store displaces, spliced before the store (or after it, from a snapshot, when
//! `V` reads the displaced value), or none when that value is not provably
//! uniquely owned.

pub(super) mod alias_handoff;
pub(super) mod aliasing;
pub(super) mod exchange;
pub(super) mod flow_escapes;
pub(super) mod joined_displaced;
pub(super) mod local_cfg;
pub(super) mod local_flow;
pub(super) mod local_reclaim;
#[cfg(test)]
mod match_arm_tests;
pub(super) mod reassign;
pub(super) mod reclaim_scan;
pub(super) mod shared_reclaim;
pub(super) mod store_generation;
pub(super) mod store_rebind;
pub(super) mod store_transfer;
pub(super) mod string_reclaim;
pub(super) mod turns;

#[cfg(test)]
mod reassign_array_tests;

#[cfg(test)]
mod exchange_store_tests;
