//! What a loop's shape lets a pass rewrite — the end its range reads once, its
//! vector form, its invariant expressions, the load it can look ahead of, its
//! early exit, and the recursion that becomes one.

pub mod auto_vectorize;
pub(crate) mod for_of_range_end;
pub mod gather_prefetch;
pub mod licm;
pub mod monotonic_break;
pub mod self_tail_call;
pub(crate) mod simd_multiversion;
