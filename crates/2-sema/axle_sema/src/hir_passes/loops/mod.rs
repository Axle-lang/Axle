//! What a loop's shape lets a pass rewrite — its vector form, its invariant
//! expressions, the load it can look ahead of, its early exit, and the recursion
//! that becomes one.

pub mod auto_vectorize;
pub mod gather_prefetch;
pub mod licm;
pub mod monotonic_break;
pub mod self_tail_call;
