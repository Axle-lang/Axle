//! Memory-shape expression lowerings : allocation (new / arena /
//! shared / stack / malloc) and collection literals
//! (array_init / array_repeat / tuple_init).

pub mod allocation;
pub mod collections;

#[cfg(test)]
mod allocation_tests;
