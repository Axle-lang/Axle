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
//! Two phases, and the order between them is the point. First, under a **shared**
//! borrow of the whole program, the tables no single body can answer for itself:
//! the destructor registry, callee argument ownership, which functions return a
//! fresh owned object or a fresh heap-env closure, which fields are
//! single-owner. Then, under a **mutable** borrow, one pass over the functions
//! that inserts cleanup, reading those tables and never recomputing them. Every
//! table a body reads is frozen before the first body is rewritten.
//!
//! ## Subsystem order
//!
//! `driver` owns both phases; `walker` threads the per-function state through the
//! mutable one. The siblings group as:
//!
//! - **the shared-borrow fact tables** — `program_tables` (what a body reads),
//!   `collectors` (the program-level collectors), `exit_retention`,
//!   `owned_object`, `closure_env`, `field_plan` / `field_store`, `own_params`,
//!   `returns_fresh` / `parked_locals` (the names a returned value is parked
//!   under) / `transferred`, `moved_out`, `elem_ownership`, `join_ownership`,
//!   `borrow_alias`, `net_zero_alias`, `withheld`, `unwind_reach` /
//!   `terminates`, `realias`;
//! - **the per-function walk** — `walker` (built by `for_function`) plus the
//!   `impl Walker` steps: `handle_stmt`, `handle_decl`, `handle_return`,
//!   `handle_store` / `future_handle` (a launch handle's hand-over),
//!   `walker_ops`, `unwind_withheld`, `block_tail`, `scope`, `emit_dec`, `first_store`,
//!   `local_cfg` / `local_flow`, `local_reclaim`, `string_reclaim`,
//!   `shared_reclaim`, `explicit_free`, `sole_use_temps`, `acquisition`,
//!   `classify`, `reclaimable_ty`;
//! - **`release`**, the vocabulary: which names reach storage, what a release
//!   is, and why one is withheld.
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

mod acquisition;
#[cfg(test)]
mod awaited_tests;
mod block_tail;
mod borrow_alias;
mod classify;
mod closure_env;
mod collectors;
mod driver;
mod elem_ownership;
mod emit_dec;
mod exit_retention;
#[cfg(test)]
mod exit_scene;
mod explicit_free;
mod field_plan;
mod field_store;
mod first_store;
mod for_function;
mod fresh_arrays;
mod future_handle;
mod handle_decl;
mod handle_return;
mod handle_stmt;
mod handle_store;
mod join_ownership;
mod local_cfg;
mod local_flow;
mod local_reclaim;
mod moved_out;
mod net_zero_alias;
mod own_params;
mod owned_object;
mod parked_locals;
mod program_facts;
mod program_tables;
mod realias;
mod reclaimable_ty;
mod release;
mod release_audit;
mod release_order;
pub(in crate::hir_passes) mod returns_fresh;
mod scope;
mod shared_reclaim;
mod sole_use_temps;
mod string_reclaim;
mod terminates;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
mod transferred;
mod unwind_reach;
mod unwind_stamp;
mod unwind_withheld;
mod walker;
mod walker_ops;
mod withheld;

/// The pass entry point: insert every scope-exit cleanup this program owes.
pub use driver::run;

// The names a sibling reaches through `super::`. Re-exported here rather than
// imported per file so the pass has one place that says where each vocabulary
// item lives, and so moving one between submodules stays a one-line change.
use closure_env::ClosureEnvDrop;
use collectors::collect_locals;
use owned_object::{drop_owned_object_nullable, is_drop_owned_object};
use scope::{CleanupEntry, CleanupScope, ScopeSerial};
use walker::Walker;

use crate::hir_analyses::alloc_routing::classify_array_buffer_init;
