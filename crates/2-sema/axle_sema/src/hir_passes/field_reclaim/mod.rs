//! Reclaim-on-reassignment for owned **fields** — free the OLD value of an
//! owned single-owner field immediately before a `receiver.field = V` store
//! overwrites it, so an owned buffer is not leaked when the field is
//! reassigned. (The sibling for owned **locals** is
//! `hir_passes::drop_insertion::local_reclaim`, which frees through
//! drop-insertion's origin-aware `mk_dec_stmt`; both share the move
//! predicates in `axle_hir_facts::ownership::reclaim`.)
//!
//! Pipeline role: an interleaved mutating step in the blocking-checks
//! schedule, after `ownership` (E0513 has established the single-owner fill
//! invariant, E0501 the move discipline) and before `drop_insertion` (whose
//! scope-exit / destructor frees release the slot's *final* value — the
//! reclaim releases each *superseded* value, a disjoint set, so no
//! allocation is freed twice). Runs on every function, including the stdlib
//! build (`StringBuilder._reserve`'s `self.data = bigger` grow is the
//! motivating leak).
//!
//! A store `receiver.field = V` where `field` is an owned single-owner heap
//! slot (`FreeArray` / `DropObject` cleanup — `HeapShared`/`HeapWeak`
//! refcounted slots are left to their existing balance) gets a reclaim of
//! the old `receiver.field` prepended.
//!
//! Safety (double-free impossible by construction): the reclaim fires only
//! for a field the analysis proves is **never aliased-out** anywhere in the
//! program and whose every store moves in a **unique fresh owner** of the
//! same allocator tier (a huge/mmap store disqualifies — the field's
//! libc-tier `FreeArray` would corrupt it); on any doubt the field is
//! disqualified (the value leaks, memory-safe, never a dangling free).
//! Constructors are excluded (see `emit`), so the reclaimed field is always
//! already set (or zero-init'd null); the null-safe `FreeArray`/`DropObject`
//! handle the null case.

use axle_hir::HirProgram;
use axle_hir_facts::ownership::retention::OwnershipFacts;

mod eligibility;
mod emit;

/// Insert reclaim-before-store for every eligible owned field reassignment.
pub(crate) fn run(program: &mut HirProgram) {
    let ownership = OwnershipFacts::build(program);
    let ctx = eligibility::FieldPlan::build(program, &ownership);
    if ctx.is_empty() {
        return;
    }
    emit::rewrite_program(program, &ctx);
}
