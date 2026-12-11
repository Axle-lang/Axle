//! What a value is owed when it is released: a coroutine's pieces, an array's
//! elements and the evidence their release requires, the decrement that frees,
//! the shared release of a trait's objects, and what a launch owes an argument.

pub mod async_drop;
pub mod element_cleanup;
pub mod element_ownership;
pub mod handed_release;
pub mod last_drop;
pub mod trait_release;
