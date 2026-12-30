//! The store rows of the appearance walk ([`super`]): which stores into a
//! candidate, or of a candidate, leave its slots this teardown's alone.
//!
//! Entry: one assignment or call argument the walk is visiting. Exit: a
//! verdict, or a disqualification recorded on the walk.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{
    HirAssignExpr, HirCallExpr, HirCompoundExpr, HirExpr, HirExprKind, HirLValue, SlotFill,
};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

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
    /// store reads a `Local` that does not say the object was fresh; one
    /// definition, an allocation, read nowhere but here says it. `let t =
    /// obj.field` is refused.
    fn stores_fresh_object(&self, value: &HirExpr) -> bool {
        match value.slot_fill() {
            SlotFill::LocalRead(local) => self.clean_temps.contains(&local),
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

    /// `true` when argument `position` of `call` is a candidate handed over whole to an
    /// `own` parameter ([`Disqualifier::own_args`]).
    pub(super) fn takes_over(&self, call: &HirCallExpr, position: usize) -> bool {
        let given = call.args.get(position);
        given.is_some_and(|arg| self.bare_candidate(arg).is_some())
            && self.own_args.hands_over(&call.target, position)
    }

    /// `true` when argument `position` of `call` lends a candidate's whole buffer to a
    /// callee that keeps nothing (`CalleeReturns::lends_buffer_of`).
    pub(super) fn lends_the_whole_array(&self, call: &HirCallExpr, position: usize) -> bool {
        call.args.get(position).is_some_and(|arg| {
            self.bare_candidate(arg).is_some()
                && self
                    .callees
                    .lends_buffer_of(&arg.ty, &call.target, position)
        })
    }

    /// `expr`, the store `store`, in value position: a block tail, a `return`, an
    /// operand. Its value is the pointer it just parked in the slot, so whatever
    /// consumes it is a second owner.
    ///
    /// `all = list();` on a binding declared without a value is where the buffer
    /// arrives, and its value is judged as an initialiser is.
    pub(super) fn visit_store_used_as_a_value(&mut self, expr: &HirExpr, store: &HirAssignExpr) {
        if let HirLValue::Local(id) = &store.target {
            if self.deferred.contains(id) && (self.acquires)(&store.value) {
                self.judge_taken_over(*id, &store.value);
                return;
            }
        }
        if let Some((array, _)) = self.element_store(expr) {
            self.disqualify([array]);
        }
        walk_hir_expr(self, expr);
    }

    /// `arr[i] += x` reads the old slot before storing, an element read in an
    /// unexamined position however the result is used.
    pub(super) fn visit_compound_store(&mut self, expr: &HirExpr, update: &HirCompoundExpr) {
        if let HirLValue::Index { receiver, .. } = &update.target {
            self.disqualify(self.bare_candidate(receiver));
        }
        walk_hir_expr(self, expr);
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

    /// Judge `value`, the buffer `id` takes over at its declaration or at a store.
    ///
    /// An array literal fills a temp of its own and yields it, so the temp's
    /// slots become `id`'s: a slot of the literal filled with an object another
    /// owner releases disqualifies `id` too. The temp is always disqualified: `id` is the
    /// name that releases the slots.
    pub(super) fn judge_taken_over(&mut self, id: LocalId, value: &HirExpr) {
        let is_a_block = matches!(value.peel_casts().kind, HirExprKind::Block(_));
        let filled = match self.bare_candidate(value) {
            Some(temp) if is_a_block => temp,
            Some(_) | None => return self.visit_expr(value),
        };
        self.visit_ahead_of_name(value);
        if self.out.contains(&filled) {
            self.out.insert(id);
        }
        self.out.insert(filled);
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
