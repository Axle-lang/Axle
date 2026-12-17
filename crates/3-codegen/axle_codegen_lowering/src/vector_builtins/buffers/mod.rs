//! Vector builtins that move lanes between a vector and memory: the contiguous
//! `load` / `store` / `storeCompressed`, the per-lane `gather` through an index
//! vector or through raw addresses, and `loadInterleaved` of one member of a
//! record read at a stride.
//!
//! Entry: the call's stamped buffer verdict (`LaneBuffer`). Exit: the vector
//! value, or the store's effect, with every access settled the way `memory`'s
//! `settle_lane_access` decides.

pub(in crate::vector_builtins) mod gather;
pub(in crate::vector_builtins) mod gather_raw;
#[cfg(test)]
mod gather_raw_tests;
#[cfg(test)]
mod gather_tests;
pub(in crate::vector_builtins) mod interleaved;
pub(in crate::vector_builtins) mod memory;
#[cfg(test)]
mod memory_tests;
