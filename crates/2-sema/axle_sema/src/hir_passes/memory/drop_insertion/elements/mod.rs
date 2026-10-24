//! Ownership of the objects held in `T[]` slots.
//!
//! Entry: the array locals of one body. Exit: the buffers whose slots solely own
//! their objects, which get `ArrayElementCleanup::DtorThenFree`; every other
//! appearance leaks rather than double-frees.

pub(super) mod elem_ownership;
pub(super) mod fresh_arrays;
