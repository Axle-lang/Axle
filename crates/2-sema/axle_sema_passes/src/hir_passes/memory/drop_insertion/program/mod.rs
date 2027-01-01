//! Program-level facts every body's rewrite reads, computed once under a shared
//! borrow before the first body is touched.
//!
//! Entry: the whole `HirProgram`, read-only. Exit: frozen tables (`ProgramTables`) —
//! destructor registry, callee argument ownership, which functions return a fresh
//! owned object or closure, which enums own a payload — that the per-function walk
//! consumes and never recomputes.

pub(crate) mod callee_returns;
pub(super) mod closure_env;
pub(super) mod collectors;
mod enum_teardown_check;
pub(super) mod fresh_locals;
pub(super) mod join_ownership;
pub(super) mod owned_object;
mod path_verdict;
pub(super) mod program_facts;
pub(super) mod program_tables;
mod return_paths;
pub(in crate::hir_passes) mod returns_fresh;
pub(super) mod unwind_owners;

#[cfg(test)]
mod fresh_return_call_tests;

#[cfg(test)]
mod recursive_return_tests;

#[cfg(test)]
mod tuple_enum_literal_tests;
