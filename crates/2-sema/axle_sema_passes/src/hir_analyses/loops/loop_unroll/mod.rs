//! Stamp `meta.unroll_directive` (`LoopUnrollDirective`) on every loop
//! statement (for-of, for-loop, while, do-while). Combines the
//! source-level `@vectorize(...)` annotation with the heuristic
//! detectors so codegen reads a single stamped directive per loop.
//!
//! Each ladder in [`decide`] asks its questions in this order and stops at the
//! first yes. For `for-of`:
//!
//!   1. Source-level `@vectorize` (always wins).
//!   2. a small `0..K` range over a heavy inner loop → `Disable`. An inner loop
//!      is heavy unless it is itself proven small (`nested`). Asked before the
//!      trip-count test, which this shape also satisfies.
//!   3. a trip count proven below `AUTOVEC_MIN_TRIP_COUNT` → `NoVectorize`.
//!   4. an `Identifier` pattern with a non-affine indexed read, in a body that
//!      is small and call-free (`boost_cost`)
//!      → `Boost(RANDOM_ACCESS_UNROLL_FACTOR)`.
//!   5. Default → `Inherit`.
//!
//! For `while` / `do-while` / C-style `for`:
//!
//!   1. Source-level `@vectorize` (always wins).
//!   2. a trip count proven below `AUTOVEC_MIN_TRIP_COUNT` → `NoVectorize`.
//!   3. the vector main loop `auto_vectorize` emitted
//!      → `Boost(AUTOVEC_INTERLEAVE_FACTOR)`.
//!   4. strided-scatter shape → `NoVectorize`.
//!   5. Default → `Inherit`.
//!
//! This pass runs after the `auto_vectorize` transform and overwrites
//! whatever `meta.unroll_directive` a loop carries, so it — not the
//! transform — is where the vector loop's interleave factor is decided.

mod annotator;
mod boost_cost;
mod decide;
mod nested;
mod random_access;
#[cfg(test)]
mod secondary_induction_tests;
mod small_unroll;
mod strided;
mod vector_main;
mod verdict;

pub(crate) use annotator::run;
