//! The stores a body is given another spelling of before anything reads it.
//!
//! Entry: a body as lowering and the earlier passes left it. Exit: each binding declared
//! without a value starts with its first store, and each store that displaces a value is a
//! statement, so the tables and the walk meet one spelling of each.

pub(super) mod first_store;
pub(super) mod nested_store;
