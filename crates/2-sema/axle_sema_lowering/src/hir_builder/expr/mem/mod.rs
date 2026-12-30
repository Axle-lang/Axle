//! Memory-shape expression lowerings : allocation (new / arena /
//! shared / stack / malloc) and collection literals
//! (array_init / array_repeat / tuple_init).

pub mod allocation;
mod array_buf_binding;
pub mod array_concat;
mod array_repeat;
pub mod collections;
pub(crate) mod ctor_check;
pub(crate) mod ownership_verbs;
pub(crate) mod shared_array;
pub(crate) mod shared_object;
pub mod struct_literal;
pub(crate) mod value_gestures;

// `allocation_tests.rs` is included by `allocation.rs` via
// `#[cfg(test)] #[path = "allocation_tests.rs"] mod tests;` —
// declaring it again here would load the file twice
// (clippy::duplicate_mod).
