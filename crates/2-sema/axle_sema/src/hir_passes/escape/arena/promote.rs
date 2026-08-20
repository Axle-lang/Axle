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
        // "does a destructor exist". The two refusals it separates are not the
        // same refusal, and only one of them is a property of this class:
        //
        // - `UserEffecting` — the teardown runs a `drop()` the user wrote. A
        //   bulk reclaim cannot run it, so the object stays on the heap. That
        //   is about the class, and no tier changes it.
        // - `FieldRelease` — the teardown runs no user code. What it owes is
        //   the deallocation of what its fields point at, and that is a
        //   question about **those fields' tiers**, not about this class. The
        //   release shape is chosen from a field's type, which names
        //   `libc::free` for an owned field wherever it lives, so a field
        //   co-resident in this arena would be handed to the wrong
        //   deallocator. The refusal is therefore the release's, borrowed.
        //
        // Reading both off one `has_dtor` bit is what made the second look
        // like a property of the class.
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
            });
            // Type annotation stays as the original `HeapOwned<T>`
            // — codegen dispatches on `kind`, not `ty`, mirroring
            // the StackPromoter contract.
        }
    }
}
