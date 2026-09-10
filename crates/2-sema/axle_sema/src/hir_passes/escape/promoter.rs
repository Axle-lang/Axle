//! `StackPromoter` — `HirVisitMut` that rewrites every confined `HeapAlloc` to
//! `StackAlloc`. Driven by [`super::promote_stack_allocations`]; reads the
//! [`axle_hir::AllocEscape`] stamp [`super::stamp_escapes`] wrote, never an
//! escape set of its own.
//!
//! **Optional.** Skipping it costs an allocation left on the heap and nothing
//! else, because the fact it acts on is written down whether it runs or not.

use std::collections::HashSet;

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirVisitMut, Reason, TypeId};

/// File this pass's verdict for one allocation or one closure environment.
///
/// Recorded on every path, and the refusal is the half that matters: an
/// allocation left on the heap is the most expensive silent outcome in a
/// language with no GC, and until now it left nothing behind saying whether it
/// escaped, or was never eligible in the first place.
fn note(node: HirNodeId, subject: Subject, outcome: Outcome, detail: &'static str) {
    record(move || Decision {
        pass: "escape_promote",
        function: None,
        node: Some(node),
        subject,
        outcome,
        detail: detail.to_string(),
    });
}

pub(super) struct StackPromoter<'h> {
    stdlib_handle_classes: &'h HashSet<TypeId>,
}

impl<'h> StackPromoter<'h> {
    pub(super) fn new(stdlib_handle_classes: &'h HashSet<TypeId>) -> Self {
        Self {
            stdlib_handle_classes,
        }
    }
}

impl<'h> HirVisitMut for StackPromoter<'h> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Walk children first so inner HeapAlloc nodes are also considered.
        walk_hir_expr_mut(self, expr);

        // A capturing closure defaults to a heap environment (always
        // safe). When the collector proved it does NOT escape the creating
        // frame, downgrade the environment to the stack — reclaimed with
        // the frame, no scope-exit free. An escaping closure keeps `Heap`.
        if let HirExprKind::Closure(closure) = &mut expr.kind {
            let confined = closure.escape.is_confined();
            if confined {
                closure.env_tier = axle_hir::EnvTier::Stack;
            }
            note(
                expr.id,
                Subject::ClosureEnvironment,
                if confined {
                    Outcome::Applied(Reason::ProvenNonEscaping)
                } else {
                    Outcome::Declined(Blocker::EscapesFrame)
                },
                if confined {
                    "environment dies with the frame"
                } else {
                    "environment outlives the creating frame"
                },
            );
            // Once the environment tier is settled, decide the refcount
            // discipline for each `Shared<T>` capture. An escaping (heap)
            // environment outlives the creating frame, so it co-owns the
            // referent: capturing bumps the strong count, and the env
            // teardown drops it. A non-escaping (stack) environment dies
            // with the frame and merely borrows the source binding's
            // reference (whose own scope-exit drop covers it) — no inc, no
            // dec. Scalars are refcount-neutral and stay `false`.
            let co_owns = matches!(
                closure.env_tier,
                axle_hir::EnvTier::Heap | axle_hir::EnvTier::Shared
            );
            for capture in &mut closure.captures {
                if matches!(capture.ty, axle_hir::HirType::HeapShared(_)) {
                    capture.refcount_on_capture = co_owns;
                }
            }
        }

        // Stdlib handle classes never allocate a real struct — the
        // LLVM value is a registry `i32` handed back by
        // `__axle_stdlib_..._new(args)`. Promoting them to
        // `StackAlloc` would make codegen's stack path materialise a
        // struct instead of emitting the direct FFI call, so skip.
        let (alloc_ty, escapes) = match &expr.kind {
            HirExprKind::HeapAlloc(a) => (Some(a.ty), !a.escape.is_confined()),
            _ => (None, false),
        };
        let is_stdlib_handle = alloc_ty
            .map(|t| self.stdlib_handle_classes.contains(&t))
            .unwrap_or(false);
        let is_heap_alloc = matches!(&expr.kind, HirExprKind::HeapAlloc(_));
        let is_promotable = is_heap_alloc && !escapes && !is_stdlib_handle;

        // Only a heap allocation has a tier to decide. Saying anything about
        // the other ninety-odd expression kinds would drown the one verdict a
        // reader came for.
        if is_heap_alloc {
            let (outcome, detail) = match (escapes, is_stdlib_handle) {
                (true, _) => (
                    Outcome::Declined(Blocker::EscapesFrame),
                    "the value outlives the frame that allocates it",
                ),
                (false, true) => (
                    Outcome::Declined(Blocker::HandleClassHasNoStorage),
                    "a stdlib handle class is a registry id, not a struct",
                ),
                (false, false) => (
                    Outcome::Applied(Reason::ProvenNonEscaping),
                    "no reference to it survives the frame",
                ),
            };
            note(expr.id, Subject::AllocationTier, outcome, detail);
        }

        if is_promotable {
            // Swap out the kind in-place, carrying the shared alloc payload.
            let old = std::mem::replace(&mut expr.kind, HirExprKind::Error);
            if let HirExprKind::HeapAlloc(alloc) = old {
                expr.kind = HirExprKind::StackAlloc(alloc);
                // Type annotation is intentionally kept as HeapOwned: codegen
                // dispatches on kind (not ty), and stack-allocated class
                // instances are semantically still "owned" values.
            }
        }
    }
}
