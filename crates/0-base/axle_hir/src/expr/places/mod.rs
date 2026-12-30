//! Which place an expression names and what a write to it changes: the walk
//! from a place to its root, the fields a value is read from or stored into,
//! the counted handle a value is read through,
//! scalar accesses through a buffer, and the bytes a target may claim.

pub mod access_bytes;
pub mod buffer_scalar;
pub mod field_leaves;
pub mod field_write;
pub mod place_root;
pub mod projection_root;
pub mod store_shape;
mod stored_handle;
pub mod writes;
