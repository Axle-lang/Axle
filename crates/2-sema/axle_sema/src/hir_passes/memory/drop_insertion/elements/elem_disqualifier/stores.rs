//! The store rows of the appearance walk ([`super`]): which stores into a
//! candidate, or of a candidate, leave its slots this teardown's alone.
//!
//! Entry: one assignment or call argument the walk is visiting. Exit: a
//! verdict, or a disqualification recorded on the walk.

use axle_hir::visitor::HirVisit;
use axle_hir::{HirAssignExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, LocalId, SlotFill};

use super::Disqualifier;

impl Disqualifier<'_> {
    /// `Some((candidate, assign))` when `e` stores into one of this array's
    /// slots.
    pub(super) fn element_store<'e>(&self, e: &'e HirExpr) -> Option<(LocalId, &'e HirAssignExpr)> {
        let HirExprKind::Assign(a) = &e.kind else {
            return None;
        };
        let HirLValue::Index { receiver, .. } = &a.target else {
            return None;
        };
        self.bare_candidate(receiver).map(|id| (id, a))
    }

    /// Condition 1: the object moved into the slot must be one nothing else
    /// owns — an allocation made here, a `null`, a struct literal over storage
    /// obtained at that expression, or a call whose every return path leaves
    /// the caller the sole owner (the same
    /// `ReturnedStorage::caller_solely_owns` verdict a `let` binding of that
    /// call is registered against).
    ///
    /// A clean temp counts too. In `let t = new Guard(); arr[i] = t;` lowering
    /// parks the producer in a name before the place that takes it over, so the
    /// store reads a `Local` and no longer says the object was fresh; one
    /// definition, an allocation, read nowhere but here says it. `let t =
    /// obj.field` is refused.
    fn stores_fresh_object(&self, value: &HirExpr) -> bool {
        match value.slot_fill() {
            SlotFill::LocalRead(local) => self.clean_temps.contains(&local.0),
            SlotFill::Call(call) => self.callees.hands_over(&call.target),
            SlotFill::NewObject
            | SlotFill::Null
            | SlotFill::StructLiteral(_)
            | SlotFill::ParamRead(_)
            | SlotFill::ZeroedBuffer
            | SlotFill::ArrayLiteral(_)
            | SlotFill::Awaited
            | SlotFill::Other => (self.fresh_by_shape)(value),
        }
    }

    /// `true` when `arg` hands a candidate's whole buffer to a parameter proven
    /// not to keep it, and the buffer's slots hold values
    /// ([`OwnershipFacts::slots_hold_values`](axle_hir_facts::ownership::retention::OwnershipFacts::slots_hold_values)).
    ///
    /// A struct leaves a slot only as a copy the callee wrote out, or as a
    /// value nothing proves fresh and which its receiver therefore does not
    /// release: the slots are still this buffer's alone when the call returns.
    /// An object slot is a pointer the callee can park, so an array of objects
    /// is not cleared here.
    pub(super) fn lends_the_whole_array(
        &self,
        arg: &HirExpr,
        target: &HirCallTarget,
        position: usize,
    ) -> bool {
        self.bare_candidate(arg).is_some()
            && self.callees.facts.slots_hold_values(&arg.ty)
            && !self.callees.retains_arg(target, position)
    }

    /// The candidate `e` re-binds, in statement position, to a buffer this
    /// scope acquired. Every value the name ever holds is then a buffer whose
    /// slots the rows judge alike, and the displaced one is released at the
    /// store by the same per-slot walk. A binding filled by a store
    /// ([`Self::deferred`]) has nothing to displace and is not one of these.
    pub(super) fn rebinds_to_acquired<'e>(&self, e: &'e HirExpr) -> Option<(LocalId, &'e HirExpr)> {
        let HirExprKind::Assign(a) = &e.kind else {
            return None;
        };
        let HirLValue::Local(id) = &a.target else {
            return None;
        };
        let rebinds =
            self.is_candidate(*id) && !self.deferred.contains(id) && (self.acquires)(&a.value);
        rebinds.then_some((*id, &a.value))
    }

    /// A store whose own value goes nowhere: check condition 1, then walk the
    /// index and the value so a candidate read inside either is still seen.
    pub(super) fn note_discarded_store(&mut self, id: LocalId, a: &HirAssignExpr) {
        if !self.stores_fresh_object(&a.value) {
            self.out.insert(id);
        }
        if let HirLValue::Index { idx, .. } = &a.target {
            self.visit_expr(idx);
        }
        self.visit_expr(&a.value);
    }
}
