//! The pass body: marks each loop whose body's arena allocations are
//! confined to one iteration.

use std::collections::HashSet;

use axle_hir::visitor::walk_hir_block;
use axle_hir::{HirBlock, HirProgram, LocalId};

use super::annotate::annotate_block;
use super::checker::Checker;
use super::origin::{collect_arena_origin_locals, collect_body_locals};

/// Walk every function body and set `meta.arena_per_iteration` on
/// each qualifying loop variant. Idempotent — running the pass twice
/// yields the same flags.
pub(crate) fn compute(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        let outer_locals: HashSet<LocalId> = HashSet::new();
        annotate_block(&mut f.body, &outer_locals);
    }
}

pub(super) fn body_qualifies(body: &HirBlock, outer_locals: &HashSet<LocalId>) -> bool {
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
