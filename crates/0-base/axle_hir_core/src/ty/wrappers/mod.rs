//! Reading a type through its wrappers: what peeling one leaves, what a pointer
//! or an array holds, what an index reads, which user type a value is, and the
//! rewriting of a type's leaves.

pub mod element_peel;
pub mod indexable;
pub mod leaves;
pub mod peel;
pub mod user_id;
