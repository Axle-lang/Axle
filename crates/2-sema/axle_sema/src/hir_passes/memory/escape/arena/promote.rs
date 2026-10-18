//! HIR rewriter — converts a `HirExprKind::HeapAlloc` whose id is
//! **not** in the frame-escape set to a `HirExprKind::ArenaAlloc`.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    ArenaId, Finalization, HirAllocStrategy, HirAllocation, HirArenaAllocation, HirExpr,
    HirExprKind, HirNodeId, TypeId,
};

use super::super::owned_util::{finalization_of, ClassTeardown};

pub(super) struct ArenaPromoter<'h> {
    frame_escaped: HashSet<HirNodeId>,
    teardown: &'h HashMap<TypeId, ClassTeardown>,
    stdlib_handle_classes: &'h HashSet<TypeId>,
}

impl<'h> ArenaPromoter<'h> {
    pub(super) fn new(
        frame_escaped: HashSet<HirNodeId>,
        teardown: &'h HashMap<TypeId, ClassTeardown>,
        stdlib_handle_classes: &'h HashSet<TypeId>,
    ) -> Self {
        Self {
            frame_escaped,
            teardown,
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
        // Not a refusal but a **registration**: a rewind runs nothing of its own,
        // so a class whose teardown does something is promoted with an
        // `axle_arena_push_finalizer` at the site, drained by the rewinding
        // scope; `Trivial` registers nothing, keeping the plain-data rewind
        // O(chunks).
        let finalizer = match finalization_of(self.teardown, ty) {
            Finalization::Trivial => None,
            Finalization::FieldRelease | Finalization::UserEffecting => {
                // A `ClassFacts` that calls a class non-trivial without naming
                // its destructor is an internal disagreement: keep the heap
                // rather than promote an object nothing would tear down.
                match self.teardown.get(&ty).and_then(|t| t.dtor) {
                    Some(f) => Some(f),
                    None => return,
                }
            }
        };

        let old = mem::replace(&mut expr.kind, HirExprKind::Error);
        if let HirExprKind::HeapAlloc(HirAllocation {
            ty,
            args,
            unwind,
            ctor_fid,
            ..
        }) = old
        {
            expr.kind = HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty,
                args,
                // A single per-function arena — codegen ignores the
                // `arena` field and uses the one `arena_allocate`
                // lowering, so id 0 is the only valid value.
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
                // The tier changes; the raising site does not. Rebuilding the
                // node with a fresh edge would drop whatever cleanups the
                // frame owes when this constructor throws.
                unwind,
                finalizer,
                // The promotion moves the storage, not the constructor: the
                // same site runs the same resolved one, so the tier change
                // carries it over rather than re-resolving (CONV-001).
                ctor_fid,
            });
            // Type annotation stays as the original `HeapOwned<T>`
            // — codegen dispatches on `kind`, not `ty`, mirroring
            // the StackPromoter contract.
        }
    }
}
