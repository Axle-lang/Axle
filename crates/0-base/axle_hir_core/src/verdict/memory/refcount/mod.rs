//! What is settled about a refcounted object: whether its count is adjusted
//! atomically, and whether its class may be held by several owning places.

pub mod refcount_atomicity;
pub mod sharing;
