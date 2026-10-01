//! What a loop's shape lets codegen assume — its terminator form, its
//! trip-count bound, the unroll directive that follows from it, and the
//! hoisting its bound enables.
//!
//! [`trip_count`] runs before [`loop_unroll`] and [`loop_bounds_hoist`], and
//! the order is stated in [`super::schedule`] because it is a real dependency:
//! a count proven tiny is what refuses a vector body.

pub(crate) mod loop_bounds_hoist;
pub(crate) mod loop_shape;
pub(crate) mod loop_unroll;
pub(crate) mod trip_count;
