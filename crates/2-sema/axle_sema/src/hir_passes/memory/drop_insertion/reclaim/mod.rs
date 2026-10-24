//! Releasing the value a reassignment supersedes: owned locals (flow-insensitive
//! floor and flow-sensitive refinement), `Shared<T>` locals, string accumulators, and
//! the re-pointing of names at a backing when `a = c` moves one name.
//!
//! Entry: a `s = V` store the walker reaches. Exit: a release spliced before the
//! store, or none when the superseded value is not provably uniquely owned.

pub(super) mod aliasing;
pub(super) mod local_cfg;
pub(super) mod local_flow;
pub(super) mod local_reclaim;
pub(super) mod reassign;
pub(super) mod shared_reclaim;
pub(super) mod string_reclaim;
