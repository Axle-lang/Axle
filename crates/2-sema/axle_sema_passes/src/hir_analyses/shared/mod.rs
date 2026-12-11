//! The mechanisms the analysis rows share — a helper that answers one question
//! and decides nothing of its own.
//!
//! A module here has no [`super::schedule`] row: a row calls it and records the
//! answer it returns. That is the whole distinction from a sibling folder, and
//! it is why they are grouped: a reader looking for "which pass stamps this"
//! finds nothing here, and a reader looking for "who computes this" finds it
//! once. The four at the bottom are visible to this phase alone.

pub(crate) mod enumerated_calls;
pub(crate) mod handle_flow;
pub(crate) mod inline_expansion;
pub(crate) mod mul_induction;
pub(crate) mod nonneg_facts;

pub(in crate::hir_analyses) mod call_graph;
pub(in crate::hir_analyses) mod callee_lists;
pub(in crate::hir_analyses) mod div_facts;
#[cfg(test)]
mod enumerated_calls_tests;
pub(in crate::hir_analyses) mod purity_compose;
pub(in crate::hir_analyses) mod return_summary;
