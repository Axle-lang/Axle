//! Auto-vectorisation of counted loops: the pass around the vectorisation engine.
//!
//! Entry: `run`, the whole program, in the post-check schedule after
//! `monotonic_break`. Exit: each counted loop the engine plans — a `for … of`
//! over a range, or a `while` that steps a counter by one — is replaced by its
//! vector form; every other loop is left exactly as it was, with the one reason
//! journalled.
//!
//! The decision is not made here. The pass is two translations around the
//! engine in `axle_sema_kernel::vectorize`:
//!
//! ```text
//!   HIR for-of ──► enter ──► description ──► engine ──► Verdict ──► leave ──► HIR
//!                  (one door in)            plan()      Plan | Refusal   (one door out)
//! ```
//!
//! - [`enter`] describes the loop in the engine's vocabulary and keeps the HIR
//!   pieces the rebuild needs; it asks nothing of the loop but what it computes.
//! - the engine answers whether the loop vectorises and how: lane count,
//!   remainder, accumulators, fused operations, guards owed.
//! - [`leave`] builds the plan as HIR and derives none of it again.
//!
//! Placement: `run_post_check`, after `monotonic_break` and before `slot_class` —
//! `slot_class` then observes the vector loop's fresh induction assignments and
//! keeps that local `Alloca`.
//!
//! ## Arithmetic that may trap
//!
//! Lanes cannot trap one iteration at a time. The entry door describes an
//! integer `+` `-` `*` or negation only when its overflow verdict permits a
//! modular rewrite (`OverflowSafety::permits_modular_rewrite`), and refuses the
//! loop otherwise. The same question is asked of a compound assignment, a fold
//! and an index recurrence.
//!
//! ## Bounds
//!
//! The vector `Load` / `Store` builtins are `BoundsCheckPolicy::Elided` by
//! contract, so a scalar access that *was* guarded cannot simply become one.
//! The entry door asks each access what its scalar guard was ([`bounds`]), the
//! engine decides what the vector loop must restate, and the exit door restates it
//! as a `HirBoundsPrecheck` on the main loop. The remainder's accesses the
//! restated guard covers drop theirs.
//!
//! The rewrite bounds its loops by arithmetic over the range's ends. Where the
//! bounds do not prove that arithmetic exact, the vector form sits behind a
//! test and the source loop runs on the other side.
//!
//! ## Facts and IDs
//!
//! The rewrite clones the loop's bounds and body across the main loop, the
//! remainder and the guards, so every reuse would carry one `HirNodeId` on
//! several nodes: the finished statement is re-stamped once, at its single
//! installation point (`axle_hir::build::refresh_stmt_ids`).
//!
//! `counts` is `BufferCounts::of_function` over the *pre-rewrite* body — the raw
//! field keeps a re-bound local's first count, so it cannot stand in for it here;
//! a parameter's count is the one its caller grants (`entry_buffer_counts`).
//! `next_local` is seeded by `hir_passes::mint_seed` because a `for-of` induction
//! is bound to a phi with no backing `HirLocal`, and published back onto the
//! function when the walk ends.
//!
//! Descent is `walk_hir_block_mut`, bottom-up, so a new statement kind cannot hide
//! a loop from the pass; every candidate's verdict is recorded once through
//! `axle_sema_decisions::record` under `Subject::Vectorisation`.

mod account;
mod bounds;
mod enter;
mod lane;
mod leave;
mod node;
mod pass;
mod probe;
mod refusal;
mod site;
mod vectorizer;
mod walk;

pub(in crate::hir_passes) use pass::run;
pub(in crate::hir_passes) use probe::{accepted_loops, LaneKind};

use vectorizer::Vectorizer;

#[cfg(test)]
mod tests;
