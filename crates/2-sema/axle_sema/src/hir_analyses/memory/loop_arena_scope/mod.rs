//! Per-loop arena scope analysis — detect loop bodies whose arena
//! allocations are provably confined to one iteration and stamp
//! `meta.arena_per_iteration = true` on the loop payload. Codegen reads
//! the flag and wraps the body between `axle_arena_mark` and
//! `axle_arena_reset_to_mark` so the per-thread arena's peak
//! footprint stays bounded by one iteration's allocations.
//!
//! # Conservative qualification rule
//!
//! A loop body qualifies when **all** of the following hold :
//!
//! 1. The body contains at least one `ArenaAlloc` (otherwise the
//!    flag is meaningless and the codegen wrap would be wasted IR).
//! 2. The body contains no `Return` and no `Throw`. Either exits
//!    the function carrying live arena state — the reset must wait
//!    for `axle_arena_reset` at function exit, not happen per-iter.
//! 3. No **arena value** is :
//!    - the rhs of an assignment whose lvalue is a local declared
//!      OUTSIDE the body (would smuggle the ref past the reset),
//!    - the returned/thrown value (covered by 2),
//!    - passed as a function call argument (callee might keep it),
//!    - embedded in an aggregate / behind `&` / laundered through a cast.
//!
//!    An "arena value" is detected by **origin**, not by the `ArenaRef`
//!    type: auto-promotion (`escape::arena::promote`) rewrites
//!    `HeapAlloc`→`ArenaAlloc` but keeps the original `.ty = HeapOwned<T>`
//!    annotation, so a type-only test is blind to every auto-promoted
//!    arena value — the dominant case. A value is arena when it flows from
//!    an `ArenaAlloc` node (directly or through a `Cast` / `Local` /
//!    `Field` / `Index` / `Deref` / `AddrOf` chain), or carries the
//!    explicit `HirType::ArenaRef` type.
//!
//! Bodies that fail the rule keep `meta.arena_per_iteration = false`: the
//! function-exit rewind still bounds total RSS, just not per-iteration.
//!
//! Every loop form is stamped by the same rule — `while`, `do-while`,
//! `for`, and `for-of` over a `Range`. The last lowers outside
//! `HirLoopBuilder` (`loops::range::for_of_range` builds its own
//! induction phi) but honours the flag identically.
//!
//! The rule is intentionally conservative: skipping a legitimate
//! per-iter candidate costs one iteration's worth of arena footprint,
//! whereas mis-firing on an escaping ref is a use-after-free.

mod annotate;
mod checker;
mod origin;

use std::collections::HashSet;

use axle_hir::visitor::walk_hir_block;
use axle_hir::{HirBlock, HirProgram, LocalId};

use annotate::annotate_block;
use checker::Checker;
use origin::{
    block_has_arena_alloc, collect_arena_origin_locals, collect_body_locals, expr_is_arena,
};

/// Walk every function body and set `meta.arena_per_iteration` on
/// each qualifying loop variant. Idempotent — running the pass twice
/// yields the same flags.
pub(crate) fn compute(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        let outer_locals: HashSet<LocalId> = HashSet::new();
        annotate_block(&mut f.body, &outer_locals);
    }
}

fn body_qualifies(body: &HirBlock, outer_locals: &HashSet<LocalId>) -> bool {
    // Detect arena values by ORIGIN, not by the `ArenaRef` type: auto-promotion
    // keeps a `HeapOwned<T>` annotation on a promoted alloc
    // (`escape::arena::promote`), so a type-only gate would miss every promoted
    // value — the use-after-free class this pass exists to prevent.
    let arena_locals = collect_arena_origin_locals(body);
    let mut checker = Checker {
        outer_locals,
        body_locals: HashSet::new(),
        arena_locals: &arena_locals,
        has_arena_alloc: false,
        escapes: false,
    };
    // Pre-pass : every local declared inside the body is "safe to
    // assign an arena ref to" without escaping the iteration.
    collect_body_locals(body, &mut checker.body_locals);
    walk_hir_block(&mut checker, body);
    checker.has_arena_alloc && !checker.escapes
}

#[cfg(test)]
mod tests;
