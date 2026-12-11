//! `StackPromoter` — `HirVisitMut` that rewrites every confined `HeapAlloc` to
//! `StackAlloc`. Driven by [`super::promote_stack_allocations`]; reads the
//! [`axle_hir_core::verdict::AllocEscape`] stamp [`super::stamp_escapes`] wrote, never an
//! escape set of its own.
//!
//! **Optional.** Skipping it costs an allocation left on the heap and nothing
//! else, because the fact it acts on is written down whether it runs or not.

use std::collections::HashSet;
use std::mem;

use axle_hir_core::ids::{HirNodeId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{EnvTier, HirClosure, HirExpr, HirExprKind};
use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::visitor::HirVisitMut;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

/// File this pass's verdict for one allocation or one closure environment.
///
/// Recorded on every path, and the refusal is the half that matters: an
/// allocation left on the heap is the most expensive silent outcome in a
/// language with no GC, so a decline says which of the two reasons it was —
/// the value escaped, or it was never eligible in the first place.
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

/// Pick the environment tier of one closure, then the refcount discipline of
/// each of its captures.
///
/// A capturing closure defaults to a heap environment, which is always safe.
/// When the collector proved the closure does **not** escape the creating
/// frame, the environment is downgraded to the stack — reclaimed with the
/// frame, no scope-exit free. An escaping closure keeps `Heap`.
///
/// # What `EnvTier::Stack` promises, and who keeps it
///
/// Codegen transcribes this tier with no guard of its own: a `Stack`
/// environment is an alloca in the creating frame, so a `Stack` verdict on an
/// environment that something outlives is a dangling read, not a leak. The
/// promise rests entirely on `closure.escape`, and exactly two routes could
/// carry an environment past its frame. Both are closed elsewhere, and a
/// change to either invalidates this downgrade:
///
/// * **stored past the frame.** A `Closure` node reaching a field, an element
///   or a `Deref` target is escaped by the collector — `store_lands_in_frame`
///   answers `false` for those three lvalues and `mark_if_heap` carries an
///   explicit `Closure` arm — so `escape` reads as escaping and the downgrade
///   is not taken.
/// * **captured by an outer closure.** A closure capturing a closure is
///   refused outright: `E0700` for a nested capturing lambda, `E0731` for a
///   non-scalar capture. No environment can name another frame's environment.
///
/// # Refcount discipline
///
/// An escaping (heap) environment outlives the creating frame, so it co-owns
/// each `Shared<T>` referent: capturing bumps the strong count and the env
/// teardown drops it. A confined (stack) environment dies with the frame and
/// merely borrows the source binding's reference, whose own scope-exit drop
/// covers it — no inc, no dec. Scalars are refcount-neutral and stay `false`.
fn settle_closure_environment(closure: &mut HirClosure, node: HirNodeId) {
    let confined = closure.escape.is_stack_promotable();
    if confined {
        closure.set_env_tier(EnvTier::Stack);
    }
    note(
        node,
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
    let co_owns = matches!(closure.env_tier, EnvTier::Heap | EnvTier::Shared);
    for capture in &mut closure.captures {
        if matches!(capture.ty, HirType::HeapShared(_)) {
            capture.set_refcount_on_capture(co_owns);
        }
    }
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

        if let HirExprKind::Closure(closure) = &mut expr.kind {
            settle_closure_environment(closure, expr.id);
        }

        // Stdlib handle classes never allocate a real struct — the LLVM value
        // is a registry `i32` handed back by `__axle_stdlib_..._new(args)`.
        // Promoting them would make codegen's stack path materialise a struct
        // instead of the direct FFI call.
        let (alloc_ty, escapes) = match &expr.kind {
            HirExprKind::HeapAlloc(a) => (Some(a.ty), !a.escape.is_stack_promotable()),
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
            let old = mem::replace(&mut expr.kind, HirExprKind::Error);
            if let HirExprKind::HeapAlloc(alloc) = old {
                expr.kind = HirExprKind::StackAlloc(alloc);
                // Type annotation is intentionally kept as HeapOwned: codegen
                // dispatches on kind (not ty), and stack-allocated class
                // instances are semantically still "owned" values.
            }
        }
    }
}
