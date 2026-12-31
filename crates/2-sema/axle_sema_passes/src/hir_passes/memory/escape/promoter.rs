//! `StackPromoter` — `HirVisitMut` that rewrites every confined `HeapAlloc` to
//! `StackAlloc`. Driven by [`super::promote_stack_allocations`]; reads the
//! [`axle_hir_core::verdict::AllocEscape`] stamp [`super::stamp_escapes`] wrote, never an
//! escape set of its own.
//!
//! **Optional.** Skipping it costs an allocation left on the heap and nothing
//! else, because the fact it acts on is written down whether it runs or not.

use std::collections::HashSet;
use std::mem;

use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::AllocEscape;

use axle_hir::expr::{CaptureSource, EnvTier, HirAllocation, HirClosure, HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::query::BindingWrites;
use axle_hir::stmt::HirStmt;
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
/// first half of the promise is `closure.escape`, and exactly two routes could
/// carry an environment past its frame. Both are closed elsewhere, and a
/// change to either invalidates this downgrade:
///
/// * **stored past the frame.** A `Closure` node reaching a field, an element
///   or a `Deref` target is escaped by the collector — `HirLValue::is_memory_place`
///   answers `true` for those three lvalues and `mark_if_heap` carries an
///   explicit `Closure` arm — so `escape` reads as escaping and the downgrade
///   is not taken.
/// * **captured by an outer closure.** A closure capturing a closure is
///   refused outright: `E0700` for a nested capturing lambda, `E0731` for a
///   non-scalar capture. No environment can name another frame's environment.
///
/// The second half is `lasting`: a stack environment has no teardown, so it takes no
/// count of the handles it captures, and each must live as long as the frame.
///
/// # Refcount discipline
///
/// A heap environment co-owns each `Shared<T>` it captures: capturing bumps the
/// strong count and the env teardown drops it. A stack one borrows the count of
/// the source binding, released when the frame ends — no inc, no dec. Scalars are
/// refcount-neutral and stay `false`.
fn settle_closure_environment(
    closure: &mut HirClosure,
    node: HirNodeId,
    lasting: &LastingBindings,
) {
    let is_confined = closure.escape.is_stack_promotable();
    let verdict = match (is_confined, lasting.hold_the_handles_of(closure)) {
        (true, true) => TierVerdict {
            outcome: Outcome::Applied(Reason::ProvenNonEscaping),
            detail: "environment dies with the frame",
        },
        (true, false) => TierVerdict {
            outcome: Outcome::Declined(Blocker::CapturedHandleEndsEarlier),
            detail: "a captured handle may be released while the environment is read",
        },
        (false, _) => TierVerdict {
            outcome: Outcome::Declined(Blocker::EscapesFrame),
            detail: "environment outlives the creating frame",
        },
    };
    if matches!(verdict.outcome, Outcome::Applied(_)) {
        closure.set_env_tier(EnvTier::Stack);
    }
    note(
        node,
        Subject::ClosureEnvironment,
        verdict.outcome,
        verdict.detail,
    );
    let co_owns = matches!(closure.env_tier, EnvTier::Heap | EnvTier::Shared);
    for capture in &mut closure.captures {
        if capture.is_a_counted_handle() {
            capture.set_refcount_on_capture(co_owns);
        }
    }
}

/// The bindings of one body that hold the value they were given until the frame ends.
///
/// ```text
/// let p = share new P(1);        // lasts: `() => p.v` may read it through `p`'s count
/// var q = share new P(2);
/// q = share new P(3);            // does not: this store releases what a closure captured
/// { let r = share new P(4); }    // does not: a closure stored outside outlives `r`
/// ```
pub(super) struct LastingBindings {
    declared_by_the_body: HashSet<LocalId>,
    written: BindingWrites,
}

impl LastingBindings {
    pub(super) fn of(function: &HirFunction) -> Self {
        let statements = function.body.stmts.iter();
        let declarations = statements.filter_map(HirStmt::as_variable_decl);
        Self {
            declared_by_the_body: declarations.map(|decl| decl.local).collect(),
            written: function.body.binding_writes(),
        }
    }

    fn contain(&self, source: CaptureSource) -> bool {
        match source {
            CaptureSource::Local(local) => {
                self.declared_by_the_body.contains(&local) && !self.written.locals.contains(&local)
            }
            CaptureSource::Param(param) => !self.written.params.contains(&param),
            CaptureSource::SelfRecv => true,
        }
    }

    /// Whether every handle `closure` captures is held by one of them.
    fn hold_the_handles_of(&self, closure: &HirClosure) -> bool {
        let mut handles = closure.captures.iter().filter(|c| c.is_a_counted_handle());
        handles.all(|capture| self.contain(capture.source))
    }
}

pub(super) struct StackPromoter<'h> {
    stdlib_handle_classes: &'h HashSet<TypeId>,
    lasting: LastingBindings,
}

impl<'h> StackPromoter<'h> {
    pub(super) fn new(
        stdlib_handle_classes: &'h HashSet<TypeId>,
        lasting: LastingBindings,
    ) -> Self {
        Self {
            stdlib_handle_classes,
            lasting,
        }
    }
}

/// Whether an object or an environment leaves the heap, and what the journal says of it.
struct TierVerdict {
    outcome: Outcome,
    detail: &'static str,
}

impl StackPromoter<'_> {
    fn tier_verdict(&self, alloc: &HirAllocation) -> TierVerdict {
        let kept = |blocker, detail| TierVerdict {
            outcome: Outcome::Declined(blocker),
            detail,
        };
        match alloc.escape {
            AllocEscape::Escapes | AllocEscape::EscapesToJoinedTasks | AllocEscape::Unproven => {
                kept(
                    Blocker::EscapesFrame,
                    "the value outlives the frame that allocates it",
                )
            }
            AllocEscape::OutlivesItsSlot => kept(
                Blocker::OutlivesItsSlot,
                "the frame owns it, and reads it after a frame slot would be reused",
            ),
            AllocEscape::SharesAHeapSlot => kept(
                Blocker::SharesAHeapSlot,
                "its name or its choice may also hold an object made elsewhere",
            ),
            AllocEscape::Confined if self.stdlib_handle_classes.contains(&alloc.ty) => kept(
                Blocker::HandleClassHasNoStorage,
                "a stdlib handle class is a registry id, not a struct",
            ),
            AllocEscape::Confined => TierVerdict {
                outcome: Outcome::Applied(Reason::ProvenNonEscaping),
                detail: "no reference to it survives the frame",
            },
        }
    }
}

impl<'h> HirVisitMut for StackPromoter<'h> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Walk children first so inner HeapAlloc nodes are also considered.
        walk_hir_expr_mut(self, expr);

        if let HirExprKind::Closure(closure) = &mut expr.kind {
            settle_closure_environment(closure, expr.id, &self.lasting);
        }

        // Stdlib handle classes never allocate a real struct — the LLVM value
        // is a registry `i32` handed back by `__axle_stdlib_..._new(args)`.
        // Promoting them would make codegen's stack path materialise a struct
        // instead of the direct FFI call.
        let verdict = match &expr.kind {
            HirExprKind::HeapAlloc(alloc) => self.tier_verdict(alloc),
            // Only a heap allocation has a tier to decide.
            _ => return,
        };
        let is_promotable = matches!(verdict.outcome, Outcome::Applied(_));
        note(
            expr.id,
            Subject::AllocationTier,
            verdict.outcome,
            verdict.detail,
        );

        if is_promotable {
            // The type stays `HeapOwned`: codegen reads the kind, and an object of the
            // stack is still one its name owns.
            expr.kind = match mem::replace(&mut expr.kind, HirExprKind::Error) {
                HirExprKind::HeapAlloc(alloc) => HirExprKind::StackAlloc(alloc),
                other => other,
            };
        }
    }
}
