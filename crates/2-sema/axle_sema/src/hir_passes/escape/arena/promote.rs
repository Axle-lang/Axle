//! HIR rewriter — converts a `HirExprKind::HeapAlloc` whose id is
//! **not** in the frame-escape set to a `HirExprKind::ArenaAlloc`.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::HirAllocStrategy;
use axle_hir::{
    ArenaId, Finalization, HirAllocation, HirArenaAllocation, HirExpr, HirExprKind, HirNodeId,
    TypeId,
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
        // The third reason is not a refusal — it is a **registration**.
        //
        // A rewind reclaims chunks as raw bytes and runs nothing, which is why
        // a class whose teardown does something could not live here: the reset
        // would skip it. The runtime keeps a list of the objects that asked
        // (`axle_arena_push_finalizer`), and every scope that rewinds runs what
        // it registered before handing the chunks back — the function scope and
        // the per-iteration loop scope alike. Only a non-trivial class ever
        // registers, so the plain-data case the arena exists for still rewinds
        // in O(chunks) with no list to walk.
        //
        // Reading this off a `has_dtor` bit is what made it look like a
        // property of the class. It is a property of the *teardown*:
        //
        // - `Trivial` — nothing to run, nothing to register.
        // - `FieldRelease` / `UserEffecting` — register the class's destructor.
        //   Its body releases the class's own fields with `libc::free` and
        //   friends, which is correct because those fields are heap-resident:
        //   `escape::place_ctor_arg` and the field-write arm frame-escape an
        //   owned child of a destructor-bearing container for exactly this
        //   reason, so no arena pointer ever reaches a libc deallocator.
        //
        // The destructor is read off `ClassFacts::dtor`, carried on the class
        // beside the verdict — no second index of the function table.
        let finalizer = match finalization_of(self.teardown, ty) {
            Finalization::Trivial => None,
            Finalization::FieldRelease | Finalization::UserEffecting => {
                // A class the fact calls non-trivial whose destructor it does
                // not name is a disagreement inside one `ClassFacts`. Keep the
                // heap rather than promote an object whose teardown nothing
                // would run.
                match self.teardown.get(&ty).and_then(|t| t.dtor) {
                    Some(f) => Some(f),
                    None => return,
                }
            }
        };

        let old = mem::replace(&mut expr.kind, HirExprKind::Error);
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
                strategy: HirAllocStrategy::ArenaBump,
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
