//! Memory-shape expression lowerings : allocation (new / arena /
//! shared / stack / malloc) and collection literals
//! (array_init / array_repeat / tuple_init). Grouped under
//! `mem/` per the S-05 audit recommendation.

pub mod allocation;
pub mod collections;

#[cfg(test)]
mod allocation_tests;
