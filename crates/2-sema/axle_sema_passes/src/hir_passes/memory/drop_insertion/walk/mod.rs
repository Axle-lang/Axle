//! The per-function walk: the state one body's rewrite carries and the statement,
//! declaration, return, throw and block-tail steps that register, reclaim and emit cleanups.
//!
//! Entry: `for_function` builds the walker from the frozen program tables. Exit: the
//! body carries its scope-exit releases and a balanced scope stack.

pub(super) mod block_tail;
pub(super) mod body_facts;
pub(super) mod bound_storage;
pub(super) mod branch_owner;
pub(super) mod callee_results;
pub(super) mod carried_fields;
#[cfg(test)]
mod carried_fields_tests;
pub(super) mod cleanup_copy;
pub(super) mod decl;
pub(super) mod element_store;
pub(super) mod emit_dec;
pub(super) mod exit_chain;
#[cfg(test)]
mod exit_chain_tests;
pub(super) mod exit_retention;
pub(super) mod exit_value;
#[cfg(test)]
mod finally_moves_tests;
pub(super) mod for_function;
#[cfg(test)]
mod handed_back_operand_tests;
pub(super) mod inline_elements;
#[cfg(test)]
mod loop_exit_tests;
pub(super) mod loops;
#[cfg(test)]
mod match_block_twin_tests;
pub(super) mod nested_blocks;
pub(super) mod return_exit;
pub(super) mod rewrite;
pub(super) mod site_decision;
pub(super) mod stmt;
pub(super) mod strong_count;
pub(super) mod throw_exit;
pub(super) mod walker;
pub(super) mod walker_ops;

#[cfg(test)]
mod try_defer_closure_tests;
