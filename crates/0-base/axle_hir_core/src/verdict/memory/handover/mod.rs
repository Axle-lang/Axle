//! What happens to a value that crosses a boundary: what a body compiled
//! elsewhere keeps, what a caller's elements wait on, whether a call moves its
//! argument into a container, and how far a store reaches.

pub mod body_keep;
pub mod caller_elements;
pub mod container_move;
pub mod store_shape;
