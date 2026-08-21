//! Memory-shape expression lowerings : allocation (new / arena /
//! shared / stack / malloc) and collection literals
//! (array_init / array_repeat / tuple_init).

pub mod allocation;
pub mod array_concat;
pub mod collections;
mod ctor_check;
mod owning_array;
pub mod struct_literal;

// `allocation_tests.rs` is included by `allocation.rs` via
// `#[cfg(test)] #[path = "allocation_tests.rs"] mod tests;` —
// declaring it again here would load the file twice
// (clippy::duplicate_mod).
