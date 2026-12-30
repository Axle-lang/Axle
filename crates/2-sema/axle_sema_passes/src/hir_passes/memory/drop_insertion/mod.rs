//! Insert end-of-scope cleanup for every local binding that owns a heap
//! allocation. The emitted shape is chosen in `emit_dec` from the binding's
//! type and originating allocation.
//!
//! Entry: the HIR after the escape analysis; `driver::run` is the door. Exit:
//! every body carries its scope-exit releases (read by codegen), and each
//! raising site carries its unwind-cleanup snapshot where anything lived.
//!
//! ## The mutation window
//!
//! Two phases, and the order between them is the point. First, under a
//! **shared** borrow of the whole program, the tables no single body can answer
//! for itself: the destructor registry, callee argument ownership, which
//! functions return a fresh owned object or a fresh heap-env closure, which
//! fields are single-owner.
//!
//! Then, under a **mutable** borrow, one pass over the functions that inserts
//! cleanup, reading those tables and never recomputing them. Every table a body
//! reads is frozen before the first body is rewritten.
//!
//! ## Subsystem order
//!
//! `driver` owns both phases; `walk` threads the per-function state through the
//! mutable one. The rest group by what they answer:
//!
//! - `program` — the shared-borrow fact tables: destructor registry, callee
//!   argument ownership, fresh-returning functions, closure environments, owning
//!   enums, the program tables a body reads;
//! - `stores` — the rewrites ahead of both: a first store becomes the declaration it
//!   fills, a nested store becomes a statement;
//! - `position` — whether a block's value is read and whether a store is a statement;
//! - `bindings` — per-binding facts: borrow and net-zero aliases, moved-out and
//!   transferred names, parked names, hand-written frees, the cleanup-shape
//!   classification;
//! - `decision` — the kernel `SiteFacts` each producer states for an allocation
//!   site, the decision it earns and the table that files it, read by the walk
//!   to learn which exits release a binding;
//! - `ledger` — the release vocabulary (`release`, `withheld`), the batch order,
//!   the open-set audit, the origin table and the cleanup frame (`scope`);
//! - `walk` — the walker and its per-statement, per-declaration, per-return and
//!   block-tail steps, `emit_dec`, and what an exit retains;
//! - `reclaim` — releasing the value a reassignment supersedes;
//! - `fields` — releasing the value a field store displaces;
//! - `handles` — `Future<T>` launch handles;
//! - `elements` — objects held in `T[]` slots;
//! - `unwind` — which `try` receives a raised class and the cleanups each raising
//!   site replays.
//!
//! ## The release ledger
//!
//! `release` states the collapse rule once: a release is filed against the
//! **backing**, aliases collapse onto it, and a second filing is refused rather
//! than created. Every operation that can revoke one ends in `Walker::honour`,
//! and `Displaced` is `#[must_use]`, so forgetting a displacement is a compile
//! error rather than a double free. The scope stack is a *maintained* structure
//! over the same fact: it holds exactly the bindings whose claim is still
//! granted, so a cleanup emitted at scope exit is the only release that backing
//! gets.
//!
//! The other direction has one door: `driver::run` closes each body's ledger
//! through `Walker::close_releases`, which is what reports storage a walk
//! acquired and no producer released — see `release_audit`.
//!
//! A `HeapShared<T>` binding is deliberately not filed: its discipline is
//! exactly-*balanced*, not exactly-*once* — every alias keeps its own
//! `RefcountDec`, matched by the `RefcountInc` `hir_passes::refcount_balance`
//! prepends — so it registers directly and the ledger never sees it.

mod bindings;
mod decision;
mod driver;
mod elements;
mod fields;
mod handles;
mod ledger;
mod position;
pub(in crate::hir_passes) mod program;
mod reclaim;
mod stores;
mod unwind;
mod walk;

#[cfg(test)]
mod awaited_tests;
#[cfg(test)]
mod chosen_names_tests;
#[cfg(test)]
mod exit_paths_tests;
#[cfg(test)]
mod exit_scene;
#[cfg(test)]
mod outlived_names_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

/// Who holds a call argument once the call returns: the door the escape walk
/// reads too, so the verdict it stamps and the release filed here agree.
pub(in crate::hir_passes::memory) use bindings::call_moves::CallMoves;
/// The pass entry point: insert every scope-exit cleanup this program owes.
pub use driver::run;

/// The pass's name: its row in the check schedule, and the pass a
/// broken-invariant diagnostic of it names.
pub(crate) const PASS_NAME: &str = "drop_insertion";

/// The objects taken out of an array field, read before the destructors are written.
pub(in crate::hir_passes::memory) use elements::slot_departures::slot_departures;
/// The fields a body takes the object of, read before the destructors are written.
pub(in crate::hir_passes::memory) use fields::taken_field::TakenFields;
/// The callee verdicts the destructor synthesis reads before this pass runs.
pub(crate) use program::callee_returns::{CalleeReturns, ProgramCallees};
