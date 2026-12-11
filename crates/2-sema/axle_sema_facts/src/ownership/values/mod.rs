//! What an expression's value is, to an ownership pass: where it escapes, whether
//! it co-owns a refcount, whether it produces an owned string, and what an array
//! literal's block yields.

pub mod escape;
pub mod literal_block;
pub mod rc;
pub mod strings;
