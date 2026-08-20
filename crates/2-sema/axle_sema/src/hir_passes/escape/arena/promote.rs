//! HIR rewriter — converts a `HirExprKind::HeapAlloc` whose id is
//! **not** in the frame-escape set to a `HirExprKind::ArenaAlloc`.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    ArenaId, Finalization, HirAllocation, HirArenaAllocation, HirExpr, HirExprKind, HirNodeId,
    TypeId,
};
use std::collections::{HashMap, HashSet};

use super::super::owned_util::finalization_of;

pub(super) struct ArenaPromoter<'h> {
    frame_escaped: HashSet<HirNodeId>,
    finalization: &'h HashMap<TypeId, Finalization>,
    stdlib_handle_classes: &'h HashSet<TypeId>,
}

impl<'h> ArenaPromoter<'h> {
    pub(super) fn new(
        frame_escaped: HashSet<HirNodeId>,
        finalization: &'h HashMap<TypeId, Finalization>,
        stdlib_handle_classes: &'h HashSet<TypeId>,
    ) -> Self {
        Self {
            frame_escaped,
            finalization,
            stdlib_handle_classes,
        }
    }
}

impl<'h> HirVisitMut for ArenaPromoter<'h> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Walk children first so nested allocs are promoted too.
        walk_hir_expr_mut(self, expr);

        let alloc_ty = match &expr.kind {
            HirExprKind::HeapAlloc(a) => Some(a.ty),
            _ => None,
        };
        let Some(ty) = alloc_ty else { return };

        // Three reasons to leave the alloc on the heap:
        //   1. It frame-escapes — caller may read after the reset.
        //   2. Stdlib handle class — value is an i64 registry handle,
        //      not a real struct.
        //   3. Tearing it down does something the reset would skip.
        if self.frame_escaped.contains(&expr.id) {
            return;
        }
        if self.stdlib_handle_classes.contains(&ty) {
            return;
        }
        // The third reason, asked as the three-valued fact rather than as
        // "does a destructor exist". Only `Trivial` passes — but the refusal it
        // states is a **scope** property now, not a class one, and the
        // distinction is what the next step turns on.
        //
        // A rewind reclaims chunks as raw bytes and runs nothing, so a class
        // whose teardown does something could not live here. That half is
        // answered: the runtime keeps a list of the objects that asked
        // (`axle_arena_push_finalizer`), the HIR node carries the destructor to
        // register, and codegen brackets a **function**-scoped arena with the
        // watermark pair that runs them. Only a non-trivial class ever
        // registers, so plain data still rewinds in O(chunks).
        //
        // What is not answered is the *loop*-scoped arena.
        // `hir_analyses::loop_arena_scope` rewinds a qualifying body every
        // iteration through a path that runs no finalizers, so a registration
        // made inside one outlives the storage it names and the run at function
        // exit walks pointers into chunks already handed back. Measured, not
        // feared: three iterations over a `drop()`-bearing class ran four
        // teardowns, two of them reading the same recycled slot.
        //
        // A tier is not where a value happens to sit. It is a fact every reader
        // of that value has to agree on, and until every scope that rewinds
        // runs what it registered, promoting here trades a leak for a double
        // teardown. The leak is the direction this refuses in.
        //
        // The destructor to register, when that day comes, is
        // `ClassFacts::dtor.function()` — carried on the class beside the
        // verdict read here, so nothing needs a second index of the function
        // table to find it.
        let finalizer: Option<axle_hir::FunctionId> = None;
        if finalization_of(self.finalization, ty) != Finalization::Trivial {
            return;
        }

        let old = std::mem::replace(&mut expr.kind, HirExprKind::Error);
        if let HirExprKind::HeapAlloc(HirAllocation {
            ty, args, unwind, ..
        }) = old
        {
            expr.kind = HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty,
                args,
                // A single per-function arena — codegen ignores the
                // `arena` field and uses the one `arena_allocate`
                // lowering, so id 0 is the only valid value.
                arena: ArenaId::new(0),
                strategy: axle_hir::HirAllocStrategy::ArenaBump,
                // The tier changes; the raising site does not. Rebuilding the
                // node with a fresh edge would drop whatever cleanups the
                // frame owes when this constructor throws.
                unwind,
                finalizer,
            });
            // Type annotation stays as the original `HeapOwned<T>`
            // — codegen dispatches on `kind`, not `ty`, mirroring
            // the StackPromoter contract.
        }
    }
}
