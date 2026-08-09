//! HIR rewriter — converts a `HirExprKind::HeapAlloc` whose id is
//! **not** in the frame-escape set to a `HirExprKind::ArenaAlloc`.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    ArenaId, HirAllocation, HirArenaAllocation, HirExpr, HirExprKind, HirNodeId, TypeId,
};
use std::collections::HashSet;

pub(super) struct ArenaPromoter<'h> {
    frame_escaped: HashSet<HirNodeId>,
    classes_with_dtor: &'h HashSet<TypeId>,
    stdlib_handle_classes: &'h HashSet<TypeId>,
}

impl<'h> ArenaPromoter<'h> {
    pub(super) fn new(
        frame_escaped: HashSet<HirNodeId>,
        classes_with_dtor: &'h HashSet<TypeId>,
        stdlib_handle_classes: &'h HashSet<TypeId>,
    ) -> Self {
        Self {
            frame_escaped,
            classes_with_dtor,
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
        //   3. Class has a user destructor — arena reset would skip it.
        if self.frame_escaped.contains(&expr.id) {
            return;
        }
        if self.stdlib_handle_classes.contains(&ty) {
            return;
        }
        if self.classes_with_dtor.contains(&ty) {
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
