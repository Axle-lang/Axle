//! How a type is represented: its ABI dimension and storage size, the layout an
//! author declared, an alignment proved for an address, and the form a
//! `T | null` takes.

pub mod align;
pub mod dimension;
pub mod layout_repr;
pub mod nullable;
