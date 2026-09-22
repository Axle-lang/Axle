//! Insert end-of-scope cleanup for every local binding that owns a heap
//! allocation. The emitted shape is chosen in [`emit_dec`] from the
//! binding's type and originating allocation:
//!
//! * `HeapShared<T>` → `HirExprKind::RefcountDec`, which pairs with the
//!   codegen-side decrement-and-drop in
//!   `axle_codegen::hir_codegen::alloc::refcount`: when the strong count
//!   reaches zero the codegen block invokes the destructor (if any) then
//!   calls `axle_shared_free`. A `Nullable<HeapShared<T>>` (a
//!   `Weak::upgrade` recovery) rides the same null-safe dec.
//! * `HeapWeak<T>` → `HirExprKind::WeakDec` — release one weak reference.
//! * A dynamic `T[]` (`Array { size: Dynamic, .. }`) →
//!   `HirStmtKind::FreeArray`, with a per-element cleanup discriminator
//!   (so a `Shared<U>[]` releases each refcount and a `User<U>[]` runs
//!   `~U()` per slot before the buffer is freed).
//! * A headerless heap array *buffer* local (`T[N](v)`, typed
//!   `HeapOwned<T>` by `promote_array_size`) → `HirStmtKind::DropArray`,
//!   freed tier-correctly: `libc::free` for the libc tier,
//!   `__axle_runtime_huge_free(base, size)` (munmap) for the mmap tier,
//!   at `ptr` (no header) or `ptr - ARRAY_HEADER_SIZE` (`malloc<T>`).
//! * A single `HeapOwned<T>` object (or the `Nullable<HeapOwned<T>>` a
//!   `Shared::try_unwrap` recovers) → `HirStmtKind::DropOwnedObject`:
//!   optional `__dtor` then `libc::free` at the raw pointer.
//! * A stack-promoted class with a `drop()` → `HirStmtKind::StackDtor`
//!   (no allocation to free — only the dtor runs before the frame pops).
//!
//! Insertion points (uniform for every shape):
//!
//! - **Fall-through** at the end of the block that declared the
//!   binding (skipped when the block already ends on a terminator).
//! - **Before `Return`** for every owning binding still in scope.
//!   A binding the returned value truly escapes through — the
//!   binding itself, or an owning projection — is skipped: the read
//!   must outlive the cleanup, or the caller would receive freed
//!   memory. When the returned value is a self-contained scalar
//!   (`is_returnable_pod`) merely *derived* from an owning binding
//!   (`return c.n;`, `return arr[0];`), the value is hoisted into a
//!   temp materialised before the frees, then every owning binding is
//!   released, then the temp is returned — the scalar can't alias
//!   freed storage, so the binding is freed instead of leaked.
//! - **Before `Throw`** — the thrown value is an exception object, so
//!   the escape-skip path applies (never the POD hoist).
//!
//! A parameter is released only when it is `own`: the caller dropped its
//! release at the call, so [`own_params`] files the verdict against the
//! parameter's backing. Every other parameter is borrowed and the caller keeps
//! ownership.
//!
//! ## One backing, one release
//!
//! This is a conservative cleanup, not a full alias analysis, and its whole
//! anti-double-free discipline is one sentence: a release is filed against the
//! **storage**, not against the binding that names it. [`release`] states the
//! vocabulary — which names exist, what a release looks like — and
//! [`axle_sema_kernel::ownership::ReleaseLedger`] holds the arity: aliases
//! collapse onto one backing, and a second filing is **refused** rather than
//! created.
//!
//! Six single-owner shapes ride it — a dynamic `T[]`, a headerless heap array
//! buffer, an owning (`string`-payload) enum value, a `Weak<T>` slot, a stdlib
//! handle's registry index, a stack object's destructor. One set and one
//! pairwise test per shape is what the ledger replaces: under that scheme a
//! seventh shape is one consultation short of correct and nothing goes red,
//! because a missing consultation and a shape nobody owes look alike from a
//! tally. `Weak<T>` is here rather than with the refcounted
//! bindings because its `WeakDec` has no `WeakInc` counterpart in the HIR, so
//! `refcount_balance` cannot raise the weak count at an alias the way it does
//! for a strong `Shared`.
//!
//! `HeapShared<T>` / `Nullable<HeapShared<T>>` are deliberately **off** the
//! ledger: each alias is a distinct strong-refcount slot, balanced one-for-one
//! by `refcount_balance`'s `RefcountInc`, so every alias keeps its own
//! scope-exit dec. Their discipline is exactly-*balanced*, not
//! exactly-*once*. That is also why a withholding carries a **reason**: a
//! `Shared` passed to a callee is borrowed and keeps its dec, while one
//! consumed by an `own ↔ Shared` transition loses it.
//!
//! ## Submodules
//!
//! The pass is read top-down through five of them, and the rest are the
//! questions they ask:
//!
//! - [`driver`] — `run`: every program-level fact computed once under a shared
//!   borrow, then one mutable pass over the bodies.
//! - [`walker`] — the per-function state that pass threads through, and the
//!   block walk that keeps the scope stack balanced.
//! - [`scope`] — one block's cleanup frame: what it owes at exit, and which
//!   block it is.
//! - [`release`] — [`release::Backed`] (the names that reach storage),
//!   [`release::ReleasePlan`] (what a release is), [`release::Withheld`] (why
//!   one is not owed) and `file_release`, the one door a registration goes
//!   through.
//! - [`withheld`] — the pre-walk seeding of that ledger: what this scope will
//!   **not** release, and why.
//! - [`handle_stmt`] — the per-`HirStmtKind` dispatcher.
//! - [`field_store`] — what a store into a field does to the value it
//!   displaces: offered to a local still reading it, released before the store
//!   when [`field_plan`] proves the field single-owner, or left alone.
//! - [`handle_decl`] — the per-binding ownership reasoning a
//!   `VariableDecl` contributes (which cleanup shape), routed to from
//!   `handle_stmt`.
//! - [`emit_dec`] — picks `StackDtor` / `FreeArray` / `DropArray` /
//!   `DropOwnedObject` / `WeakDec` / `RefcountDec` for a single owning
//!   binding at scope exit.
//! - [`owned_object`] — the one reading of "is this a single heap object freed
//!   at its raw pointer", shared by the registration and emission sides.
//! - [`closure_env`] — whether a callee hands back a heap closure environment
//!   its caller owns, and what that teardown must release.
//! - [`collectors`] — the pre-walk `HirVisit` passes that fill the
//!   withholdings (`collect_locals`, `collect_transition_consumed`,
//!   `collect_explicit_freed`), and the peelers that say which place an
//!   expression names.
//! - [`moved_out`] — the fourth of those pre-walks: which locals this body
//!   hands to a new owner, read off the callee's parameter ownership.
//! - [`walker_ops`] — the shared cleanup mechanics (loop/exit dec
//!   emission, the return-value temp minter, the classification hooks).
//! - [`unwind_reach`] — which enclosing `try` receives what a raising site
//!   raises, and therefore where that site's releases start.

mod acquisition;
mod block_tail;
mod borrow_alias;
mod classify;
mod closure_env;
mod collectors;
mod driver;
mod elem_ownership;
mod emit_dec;
mod explicit_free;
mod field_plan;
mod field_store;
mod first_store;
mod handle_decl;
mod handle_return;
mod handle_stmt;
mod local_cfg;
mod local_flow;
mod local_reclaim;
mod moved_out;
mod own_params;
mod owned_object;
mod realias;
mod reclaimable_ty;
mod release;
pub(in crate::hir_passes) mod returns_fresh;
mod scope;
mod sole_use_temps;
mod terminates;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
mod transferred;
mod unwind_reach;
mod walker;
mod walker_ops;
mod withheld;

/// The pass entry point: insert every scope-exit cleanup this program owes.
pub use driver::run;

/// Re-exported for `hir_passes::async_lowering`: the exact node-id
/// predicate `stamp_throwing_calls` uses to key `call_site_unwind_cleanups`,
/// needed there to scope a later rewrite of that side table to one
/// function's own entries (see `walker_ops::collect_throwing_site_ids`).
pub(crate) use walker_ops::collect_throwing_site_ids;

// The names a sibling reaches through `super::`. Re-exported here rather than
// imported per file so the pass has one place that says where each vocabulary
// item lives, and so moving one between submodules stays a one-line change.
use closure_env::ClosureEnvDrop;
use collectors::collect_locals;
use owned_object::{drop_owned_object_nullable, is_drop_owned_object};
use scope::{CleanupEntry, CleanupScope, ScopeSerial};
use walker::Walker;

use crate::hir_analyses::alloc_routing::classify_array_buffer_init;
