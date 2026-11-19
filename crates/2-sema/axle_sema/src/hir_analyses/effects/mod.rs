//! What calling a function does — the effect set codegen reads to emit an
//! attribute, skip a poll, or qualify a call.
//!
//! Every module here answers a question about one function's *behaviour at its
//! call sites*: does it throw, does it free, does it use the arena, does it
//! terminate, is it pure, what does it write in its caller's memory, is it
//! cold, is its call in tail position. The fact
//! lands on the function or on the call node.

pub(crate) mod arena_usage;
pub(crate) mod call_effects;
mod call_effects_tables;
pub(crate) mod callee_writes;
pub(crate) mod cold_fn;
pub(crate) mod error_numbering;
pub(crate) mod failure_record;
pub(crate) mod hash_key_usage;
pub(crate) mod may_throw;
pub(crate) mod nofree;
pub(crate) mod purity;
pub(crate) mod tail_call;
pub(crate) mod tail_expr;
pub(crate) mod termination;

#[cfg(test)]
mod failure_record_tests;
