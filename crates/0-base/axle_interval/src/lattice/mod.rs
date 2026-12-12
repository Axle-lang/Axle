//! The interval lattice: the set, its order, the saturating endpoint arithmetic
//! under it, and the join of a storage cell's writers.
//!
//! Entry: endpoints as `i128`, [`NEG_INF`] / [`POS_INF`] standing for ∓∞.
//! Exit: every operation answers an [`Interval`] that is a superset of the
//! concrete values it stands for.

mod cell;
pub(crate) mod endpoint;
mod interval;

pub use endpoint::{sat_add, sat_sub};
pub use interval::{Interval, NEG_INF, POS_INF};
