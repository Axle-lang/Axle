//! The whole-program fixpoint — the facts that hold *because they hold*: a loop
//! invariant and an entry precondition that are mutually inductive, neither
//! provable first.
//!
//! ## Why neither half proves alone
//!
//! A container filled through a helper is the canonical instance: the caller
//! maintains `n ≤ v.size()` only because the helper leaves `n < v.size()` at its
//! exit, which it proves only under its own entry precondition `n ≤ v.size()`,
//! which the call site establishes only under the caller's loop invariant. No
//! partial engine reaches it — a summary tier without entry preconditions proves
//! nothing at that exit, an entry-precondition tier without the loop invariant
//! never discharges the site — so both are assumed at once.
//!
//! ## The guess-and-verify
//!
//! Start with every candidate active (the optimistic guess), then repeatedly drop
//! the ones a round refutes until a round removes nothing — the kernel's
//! [`axle_sema_kernel::dataflow::assume_verify_loop_invariants`] driver, a
//! greatest fixpoint over the candidate set. Each round re-solves the per-function
//! constraints under the surviving candidates and retracts any a counterexample
//! at the site, the exit or the loop head contradicts.
//!
//! ## Shape and soundness
//!
//! The relation lives on opaque keys (the difference-bound domain's vocabulary),
//! so a candidate is a key pair plus an offset, not a typed value; one that
//! survives the rounds is a fact every participating function may rely on — its
//! loop invariant at the head, its exit bound at the return. The rounds are
//! bounded by a work budget; exceeding it drops the remaining candidates rather
//! than approximating. Everything fails closed: the worst outcome is that no
//! candidate survives and the ordinary per-function solve stands — a guess never
//! confirmed is dropped, never assumed.
//!
//! Wiring only; each file holds one responsibility:
//! - `unit` — one function's prepared inputs, its seal state and its solution;
//! - `assumed` — what one round assumes of each unit;
//! - `candidate` — a guessed fact and whether a round re-establishes it;
//! - `fixpoint` — the greatest-fixpoint driver over the candidate set;
//! - `keys` — the canonical interface key layout a stored summary is written in;
//! - `propose` — the cost filter that proposes the candidates worth trying;
//! - `sites` — the recorded call sites and the facts every one of them proves.

mod assumed;
mod candidate;
mod fixpoint;
mod keys;
mod propose;
mod sites;
mod unit;

pub(crate) use assumed::Assumed;
pub(crate) use unit::{SealState, SolveContext, Unit, UnitSolution, UnitState};
