//! Conditional-fault elision — the consumer.
//!
//! `fault_summary` extracts, per function, the relational guard `P` under which
//! it faults (returns `null`). This module discharges `¬P` at a call site — when
//! the caller's dominating guards + non-negativity prove the fault impossible —
//! and **retargets** the whole `recv.f(args) ?? default` idiom to `f`'s happy-path
//! expression, substituted for the actuals: no call, no nullable box, no `??`.
//!
//! **General, not container-specific.** The recognition keys on shape: a function
//! that faults `null` on `idx < 0 || idx >= self.<F>` and otherwise returns
//! `self.<D>[idx]` is a *bounded read*; a function returning `self.<F>` is a
//! *length accessor*; they compose when they name the same field `F`. `ArrayList`
//! is the first instance — a `Matrix`, a user `RingBuffer` with the same shapes
//! drop in with no change.
//!
//! **Soundness (the most dangerous rewrite in the compiler).** A retarget turns a
//! null-returning call into a raw unchecked access. Every gate defaults to
//! keeping the call: the fault guard must be *fully* discharged
//! (`0 <= idx < recv.len`), the element must be an ownership-free scalar (an
//! unchecked read *returned* as a co-owned `Shared<T>` double-frees), and the
//! discharge is purely from a **dominating** guard on the same binding plus a
//! proven non-negativity — never a guess. A guard dominates a loop body or a
//! handler only if nothing in the *whole* statement can invalidate it, because
//! both are entered again after a later statement has run.
//!
//! The symmetric **write channel** (`write`) retargets a statement-context
//! `recv.set(i, v)` whose out-of-range `throw` the same proof discharges to a raw
//! unchecked store `recv.<D>[i] = v`.
//!
//! Wiring only; each file holds one responsibility:
//! - `run` — the pass entry;
//! - `lower` — the whole-program indexes, the guard-threading carrier and the
//!   read retarget;
//! - `route` — statement routing, one arm per `HirStmtKind`;
//! - `guard` — the discharge proof shared by both channels;
//! - `kill` — which guards a statement invalidates;
//! - `recognise` — the shape predicates and the accessor indexes;
//! - `splice` — the stateless graft helpers;
//! - `write` — the write channel.

mod guard;
mod kill;
mod lower;
mod recognise;
mod route;
mod run;
mod splice;
#[cfg(test)]
mod test_support;
mod write;

pub(crate) use recognise::{bounded_read_stamp, length_return, non_fault_return, oob_guard_shape};
pub(crate) use run::run;
pub(crate) use splice::substitute;
#[cfg(test)]
pub(crate) use test_support::recognised_bounded_writes;
pub(crate) use write::single_index_store;
