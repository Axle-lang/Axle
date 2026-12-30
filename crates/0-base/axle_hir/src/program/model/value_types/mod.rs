//! What a type's values are in memory: which own nothing, which can carry the
//! address of an object, and which can be compared for equality.

pub mod equality_shape;
pub mod object_address;
pub mod owned_resource;
pub mod value_type;
