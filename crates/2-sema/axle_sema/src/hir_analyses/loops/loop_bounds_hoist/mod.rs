//! Loop bounds-check hoisting — replace the per-iteration guards of a counted
//! loop nest's array accesses with one precheck per access group, before the
//! nest.
//!
//! The third bounds-elision analysis, beside [`super::range`] and
//! [`super::bounds_dom`]: it targets loops whose bound is a runtime value. Each
//! guarded access's index is read as a canonical recurrence over the nest's
//! counters, cursors and derived locals
//! ([`axle_hir_facts::loops::canon`]); accesses to one array that differ by a
//! literal form a group; a group's span over the nest is checked once in the
//! preheader ([`axle_hir::HirBoundsPrecheck`], transcribed by codegen) and its
//! guards are flipped to `Elided`.
//!
//! # Soundness
//!
//! A wrong hoist is an out-of-bounds access with the trap gone; a precheck
//! stricter than the guards is a trap the program never had. A group is
//! prechecked only when every obligation holds:
//!
//!   * **The loop is counted and its induction exact** — no wrap before the
//!     limit, a `while` comparing in the induction's own type
//!     ([`nest::induction_exact`]).
//!   * **The window comes from accesses that run on every iteration** — and
//!     the body cannot be left early ([`unconditional`]).
//!   * **One signed width, or none** — the kernel's wrap argument then makes
//!     every elided index the checked one, and a failing precheck a trap the
//!     loop would have hit ([`groups`], `axle_sema_kernel::induction::span`).
//!   * **Every value the precheck reads holds for the whole nest** — the
//!     bounds, the array's length, each place the index reads: no place the
//!     region writes, none declared inside, no field reached through a shared
//!     object ([`keys::field_base`]).
//!   * **Nothing in the region can move an array** — no release, destructor,
//!     suspension or `synchronized` block, and no user call that is not stable
//!     ([`scan::BodyScan`]).
//!
//! A call is exempt only on a verdict: a pure builtin / SIMD call, or a callee
//! in [`stable_callees::StableCallees`] — one that cannot free, reallocate or
//! re-point an array, cannot store through a pointer, stores only scalars, lets
//! no exception out and always returns or traps. The callee is the function
//! the target names: a free function, a method (class dispatch is static, so a
//! `Method` target is one body), or every implementer of a trait slot, all of
//! which must be stable. Anything else keeps its guards
//! ([`scan::BodyScan::note_call`]). The slots a stable callee stores join the
//! region's own writes, so a bound or an index reading one is no longer
//! invariant.
//!
//! An unsynchronised concurrent mutation of a shared array is a data race with
//! or without the guard. Like its siblings the pass only ever writes `Elided`.

mod base;
mod bound_invariance;
mod callee_stores;
mod exactness;
mod groups;
mod keys;
mod nest;
mod run;
mod scan;
mod sites;
mod stable_callees;
mod unconditional;
mod verdict;
mod writes;

pub(crate) use groups::width_of;
/// Re-exported so [`crate::hir_passes::loops::auto_vectorize`] asks
/// non-negativity of the same reader rather than a second inline `n >= 0`.
pub(crate) use keys::nonneg_literal;
pub(crate) use run::run;
