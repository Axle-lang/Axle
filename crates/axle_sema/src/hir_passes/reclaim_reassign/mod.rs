//! Reclaim-on-reassignment — free the OLD value of an owned single-owner
//! slot immediately before a store overwrites it, so an owned buffer is not
//! leaked when its holding slot is reassigned.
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
//! Scope (this stage): **fields only**. A store `receiver.field = V` where
//! `field` is an owned single-owner heap slot (`FreeArray` / `DropObject`
//! cleanup — `HeapShared`/`HeapWeak` refcounted slots are left to their
//! existing balance) gets a reclaim of the old `receiver.field` prepended.
//!
//! Safety (double-free impossible by construction): the reclaim fires only
//! for a field the analysis proves is **never aliased-out** anywhere in the
//! program and whose every store moves in a **unique fresh owner**; on any
//! doubt the field is disqualified (the value leaks, memory-safe, never a
//! dangling free). Zero-init makes the pre-first-store field null, and the
//! reclaim's `FreeArray`/`DropObject` are null-safe, so the ctor's first
//! store reclaims a null (no-op).

use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_hir::HirProgram;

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
