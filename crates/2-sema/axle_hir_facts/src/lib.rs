//! Layer: L2 — Analysis — pure functions over the L1 structures.
//! Depends on: axle_common (L1), axle_diagnostics (L1), axle_hir (L1), axle_sema_kernel (L0).
//!
//! The facts several `axle_sema` passes read, derived once.
//!
//! # What this crate is for
//!
//! A pass that needs to know whether a callee retains its argument, which locals
//! a body writes, or what place an expression names can answer the question
//! itself. When two of them do, the two answers can differ — and the ones here
//! are not the kind where a disagreement costs an optimisation. `retains_arg`
//! read one way frees a buffer the callee still holds; a missed alias registers
//! a second cleanup on one allocation. The failure is a double free or an
//! unguarded access, and it lands far from the pass that caused it.
//!
//! So the derivation lives here once and every consumer reads down into it.
//!
//! # The membership rule
//!
//! A module belongs in this crate when all three hold:
//!
//! 1. it **derives** a fact by walking the HIR;
//! 2. it decides nothing — no stamp, no rewrite, no diagnostic, no HIR built;
//! 3. the fact must have **exactly one answer**, because two derivations that
//!    disagree are a memory bug rather than a missed optimisation.
//!
//! What the rule refuses is the useful half. A scheduled pass that stamps a
//! field fails (2), even when a second family reads its output. The pass
//! schedule's invalidation domain and its diagnostic sink fail (1) — they name
//! what a rewrite *spoils* and how a refusal reads, never a property of a
//! program; they live in `axle_sema::pass`, beside the tables that declare them.
//! An evaluator carrying its own overflow policy fails (2) even though it
//! derives: a policy is a decision.
//!
//! The rule is written here rather than in a review checklist because it is the
//! part that has to survive. A crate named for its *relationship* to others —
//! shared, common, utils — admits anything used twice, and the first module
//! admitted on that basis is the one that makes the boundary meaningless.
//!
//! # Why a crate rather than a module
//!
//! This layer sits under every pass family, and Rust enforces no order between
//! modules of one crate. Spelled as a module, "nothing here reaches back up
//! into a consumer" is a claim a `//!` makes and nothing checks — an ordinary
//! `use` breaks it and compiles. Spelled as a crate, cargo refuses the cycle,
//! and `check_layers.sh` pins the edges that would not be cycles and would
//! still be wrong.
//!
//! # Direction of conservatism
//!
//! Every module here states which way it errs, because none of them is
//! symmetric. The general shape: these facts gate *removals* — a cleanup not
//! registered, a guard elided, a value folded — so over-reporting costs an
//! optimisation and under-reporting costs correctness. A module that departs
//! from that shape says so at its `//!`.

pub mod call;
pub mod cfg;
pub mod int;
pub mod loops;
pub mod ownership;
pub mod place;

/// The front-end round trip the whole-program guards are written against.
#[cfg(test)]
mod test_support;
