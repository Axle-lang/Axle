//! Loop bounds-check hoisting — replace a counted loop's per-iteration
//! `arr[i]` guard with ONE precheck `n <= arr.length` before the loop.
//!
//! # Pipeline role
//!
//! The third bounds-elision analysis, beside [`super::range`] (interval
//! proof for a static length) and [`super::bounds_dom`] (a dominated
//! duplicate guard). Those target accesses provable *at compile time*;
//! this one targets the counted loop `for (i of L..n) { arr[i] }` /
//! `i = L; while (i < n) { arr[i]; i = i + s }` where the bound `n` is a
//! runtime value unrelated to `arr.length`. A per-iteration `icmp uge i,
//! length → trap` cannot be proved away — but it is loop-invariant: `i < n`
//! for every iteration, so if `n <= length(arr)` holds once at entry, every
//! `arr[i]` is in bounds. The pass stamps that single precheck onto the
//! loop ([`HirForOfStmt::bounds_prechecks`] / [`HirWhileStmt`]) and flips
//! each `arr[i]` guard to `Elided`; codegen emits the preheader trap and
//! bare GEPs (CONV-001, no codegen shape decision).
//!
//! # Soundness (paramount)
//!
//! A wrongly-hoisted guard is an out-of-bounds access with the trap gone.
//! Every gate below is a proof obligation; a loop is hoisted only when all
//! hold (else it keeps every per-iteration guard):
//!
//!   * **Some access runs on every iteration** — the precheck speaks about
//!     every `i` in `[0, n)`, where the guard it replaces only ever spoke
//!     about the index actually reached. Unless one `arr[i]` runs each
//!     iteration, a bound past the length is a trap the compiler invents
//!     rather than lifts ([`every_iteration`]).
//!   * **`i >= 0` at every access** — the lower bound is a non-negative
//!     literal (`for` range start / `while` init) and `i` only ever moves
//!     up by a positive step, so `i >= L >= 0`.
//!   * **`i < n` at every access** — `i < n` holds at body entry (the
//!     guard) and `i` is unchanged until the trailing increment, so every
//!     `arr[i]` sees `i < n`; `n <= length` then puts it in bounds.
//!   * **Bound loop-invariant** — the bound is re-evaluated each iteration
//!     but prechecked once, so it must reference no place the body
//!     reassigns and contain no call (else it could grow past `length`).
//!   * **Array length loop-invariant** — the body runs no user code that
//!     could reallocate through an alias, the array is never reassigned /
//!     `&`-taken, is not declared inside the body, and is not a **shared**
//!     object's field ([`keys::field_base`]). An element store `arr[i] = …`
//!     is fine. "Runs no user code" is wider than "holds no `Call` node": a
//!     constructor, a `super(…)`, a destructor a cleanup statement invokes,
//!     and a release that hands a block back to the allocator all reach as
//!     far as a named call and none of them is spelled as one
//!     ([`scan::BodyScan`]). `spawn` / `await` are excluded for the
//!     neighbouring reason — another thread could reallocate at the
//!     suspension point.
//!
//! A pure builtin / SIMD call (`sortKey`, `compare`) is exempt from the
//! call gate — it computes over values and reaches no array binding.
//!
//! Concurrency: an unsynchronised concurrent mutation of a shared array is
//! a data race (UB) with or without the guard, and the call / `spawn` /
//! `await` gate plus the shared-field exclusion keep every case this pass
//! *can* observe guarded. Like its siblings it only ever writes `Elided`.

mod bound_invariance;
mod every_iteration;
mod forof;
mod keys;
mod scan;
mod verdict;
mod whileloop;

use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{HirProgram, HirStmt, HirStmtKind, NodeIdAllocator};

/// Stamp loop bounds prechecks across every user function body.
///
/// Skips native and `is_template_body` generic templates. The template
/// skip is load-bearing for soundness AND for the stdlib optimisation: a
/// generic template compiled at stdlib-build time is stored as a class's
/// carried `generic_body`; hoisting it there would flip its `arr[i]` guard
/// to `Elided` while the precheck (stamped on the loop, not the `Index`)
/// does not round-trip through the generic-body clone — leaving each
/// instance with an elided guard and no trap. Skipping the template keeps
/// the carried body `Checked`; the concrete **instance** (`carried_body`,
/// `is_template_body == false`) is then hoisted here, at use time, where its
/// precheck references the instance's own locals and is emitted straight to
/// codegen. So the stdlib collections DO get the elision — just on the
/// instance, never the template. (Async frames are rewritten before this
/// phase — a leftover `is_async` body carries none of the index loops this
/// targets.)
pub(crate) fn run(program: &mut HirProgram) {
    // `commit_hoist` splices cloned bound / receiver copies into the
    // prechecks; it re-stamps them from this allocator to keep node ids
    // unique program-wide (I-SEMA-5).
    let mut ids = program.take_node_id_allocator();
    for function in program.iter_user_functions_mut() {
        if function.is_async || function.is_template_body {
            continue;
        }
        let mut hoister = Hoister { ids: &mut ids };
        hoister.visit_block(&mut function.body);
    }
    program.restore_node_id_allocator(ids);
}

/// Walks each body; at every counted loop attempts the hoist, then descends
/// so nested loops are handled too. A `while`'s init lives in the enclosing
/// block, so the hoister inspects the statement *sequence* (via
/// [`whileloop::hoist_while_seq`]) rather than the `While` node alone.
struct Hoister<'a> {
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for Hoister<'_> {
    fn visit_block(&mut self, block: &mut axle_hir::HirBlock) {
        whileloop::hoist_while_seq(&mut block.stmts, self.ids);
        // Descend into every statement (nested loops / blocks) as usual.
        for stmt in &mut block.stmts {
            self.visit_stmt(stmt);
        }
        if let Some(result) = &mut block.result {
            self.visit_expr(result);
        }
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::ForOf(fo) = &mut stmt.kind {
            forof::hoist_for_of(fo, self.ids);
        }
        walk_hir_stmt_mut(self, stmt);
    }
}
