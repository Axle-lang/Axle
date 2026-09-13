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
//!
//! A constructor is the one place a field's prior content is not guaranteed
//! to be a value: before the first store the slot holds whatever `zero_init`
//! left, and an elided memset leaves garbage. So the general walk stays out
//! of one, and `emit::ctor_restores` covers it under the single rule that
//! needs no such guarantee — a store is reclaimed only when a **previous
//! store to the same field sits earlier in the same statement list**, so the
//! value being freed is one this constructor is seen to place. That is what
//! releases a field initialiser (`buf : i64[] = malloc<i64>(4);`, prepended
//! to every constructor body) that the constructor then assigns over.

//! # What became of each displaced value
//!
//! Every field store this pass looks at is a resource on
//! [`axle_sema_kernel::ownership::ReleaseLedger`] — keyed by the **store**, not
//! the field, because a field is a place that outlives every value it holds and
//! each store displaces a different allocation. The verdict is filed there: a
//! claim when a reclaim is spliced, a withholding carrying its reason when one
//! is not. `ledger`'s own docs carry what that buys and what it does not.
//!
//! The point of filing a refusal is that this pass refuses *often* — every
//! clause declines rather than frees on an unproven fact — and a refusal that
//! leaves no trace reads exactly like a case nobody wrote. A store that reaches
//! neither verdict is what `Accounting::unaccounted` counts, and it is zero by
//! construction: `Verdict` has no third arm.

use axle_hir::HirProgram;

use axle_hir_facts::ownership::retention::OwnershipFacts;

mod ctor;
mod eligibility;
mod emit;
mod ledger;

/// Insert reclaim-before-store for every eligible owned field reassignment.
pub(crate) fn run(program: &mut HirProgram) {
    let ownership = OwnershipFacts::build(program);
    let ctx = eligibility::FieldPlan::build(program, &ownership);
    if ctx.is_empty() {
        return;
    }
    emit::rewrite_program(program, &ctx);
}
