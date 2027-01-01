//! Reading a place again right after a store into it: `HirExpr::store_read_back`.
//!
//! An assignment has the value it stored. A pass that turns one into a statement
//! has to spell that value some other way, and the place itself is the only
//! spelling that adds no second owner.
//!
//! Entry: an assignment as lowering built it. Exit: a read of its target, or
//! `None` when spelling the target twice would run something twice or name
//! another place.

use crate::build::id_refresh;
use crate::expr::{
    Binding, ExprWrite, HirAssignExpr, HirExpr, HirExprKind, HirFieldExpr, HirIndexExpr, HirLValue,
    PlaceRef, PlaceStep, WriteReach,
};
use crate::program::NodeIdAllocator;
use crate::visitor::{walk_hir_expr, HirVisit};

impl HirExpr {
    /// The place this assignment stores into, read as a value of the same type.
    ///
    /// `None` for an expression that is no assignment, for a target reached
    /// through a call or a computed index, and for one the stored value itself
    /// moves: `h.f = (h = other).f` leaves `h.f` naming another object's field.
    pub fn store_read_back(&self, ids: &mut NodeIdAllocator) -> Option<HirExpr> {
        let HirExprKind::Assign(store) = &self.kind else {
            return None;
        };
        if store.rebinds_a_name_of_its_target() {
            return None;
        }
        let place = store.target.read_kind(ids)?;
        Some(HirExpr::new(ids.fresh(), self.span, self.ty.clone(), place))
    }

    /// The parts of this assignment's target that a name must hold before the
    /// place can be spelled twice: the object a call hands back, an index that runs
    /// something, a name the assignment itself rebinds.
    ///
    /// In the order the target evaluates them. `None` when the place lies in a value
    /// nothing holds, or behind a raw pointer.
    pub fn store_target_parts(&mut self) -> Option<Vec<&mut HirExpr>> {
        let HirExprKind::Assign(store) = &mut self.kind else {
            return None;
        };
        let names_move = store.rebinds_a_name_of_its_target();
        let mut parts = store.target.evaluated_parts()?;
        parts.retain(|part| match part.is_pure_leaf() {
            true => names_move,
            false => part.as_int_literal().is_none(),
        });
        Some(parts)
    }

    /// What is evaluated to reach the storage this receiver gives access to: the
    /// receiver itself when it is an address, or what holds the value it is.
    ///
    /// A value struct or a `T[N]` is never one of them. Naming it copies it, and a
    /// store through the name would land in the copy.
    // Any other expression makes a value nothing holds, whatever its kind.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn evaluated_parts(&mut self) -> Option<Vec<&mut HirExpr>> {
        if !self.ty.is_laid_out_in_its_holder() {
            return Some(vec![self]);
        }
        match &mut self.kind {
            HirExprKind::Local(_) | HirExprKind::Param(_) => Some(Vec::new()),
            HirExprKind::Field(field) => field.receiver.evaluated_parts(),
            HirExprKind::Index(slot) => slot_parts(&mut slot.receiver, &mut slot.idx),
            _ => None,
        }
    }

    /// `true` when this value lies in the slot of a binding, with no address in
    /// between: rebinding the name writes the same storage.
    fn lies_in_a_binding(&self) -> bool {
        self.ty.is_laid_out_in_its_holder()
            && match self.as_place() {
                Some(PlaceRef::Local(_) | PlaceRef::Param(_)) => true,
                Some(PlaceRef::Field(field)) => field.receiver.lies_in_a_binding(),
                Some(PlaceRef::Index(slot)) => slot.receiver.lies_in_a_binding(),
                Some(_) | None => false,
            }
    }

    /// `true` when a second spelling of this receiver runs nothing and names the
    /// same storage: a binding, a field of one, or a slot at a fixed index.
    fn is_spelled_twice_alike(&self) -> bool {
        match self.as_place() {
            Some(PlaceRef::Field(field)) => field.receiver.is_spelled_twice_alike(),
            Some(PlaceRef::Index(slot)) => slot.names_a_stable_slot(),
            Some(_) | None => self.is_binding_place(),
        }
    }

    /// This expression under node ids of its own, for a second spelling of it.
    fn spelled_again(&self, ids: &mut NodeIdAllocator) -> Box<HirExpr> {
        let mut copy = self.clone();
        id_refresh::refresh_subtree_ids(&mut copy, ids);
        Box::new(copy)
    }
}

/// What is evaluated to reach the slot `array[index]`, the index last.
fn slot_parts<'e>(array: &'e mut HirExpr, index: &'e mut HirExpr) -> Option<Vec<&'e mut HirExpr>> {
    let mut parts = array.evaluated_parts()?;
    parts.push(index);
    Some(parts)
}

impl HirAssignExpr {
    /// `true` when evaluating the assignment rebinds a name its target is spelled
    /// with: the store then lands in what the name held before.
    pub fn rebinds_a_name_of_its_target(&self) -> bool {
        let mut rebound = Rebound {
            names: self.target.names_it_goes_through(),
            found: false,
        };
        rebound.visit_lvalue(&self.target);
        rebound.visit_expr(&self.value);
        rebound.found
    }
}

/// Looks for a store that rebinds one of `names`.
struct Rebound {
    names: Vec<Binding>,
    found: bool,
}

impl HirVisit for Rebound {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let written = expr
            .kind
            .write()
            .and_then(|write: ExprWrite<'_>| write.binding(WriteReach::Rebinding));
        self.found |= written.is_some_and(|name| self.names.contains(&name));
        walk_hir_expr(self, expr);
    }
}

impl HirLValue {
    /// What is evaluated to reach this place, in order. `None` for a place nothing
    /// is evaluated for, and for one no name can stand in for.
    fn evaluated_parts(&mut self) -> Option<Vec<&mut HirExpr>> {
        match self {
            HirLValue::Field { receiver, .. } => receiver.evaluated_parts(),
            HirLValue::Index { receiver, idx, .. } => slot_parts(receiver, idx),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {
                None
            }
        }
    }

    /// The names this place is reached through: the binding it starts from, and each
    /// index that is a bare name. Not the binding a value struct or a `T[N]` lies in,
    /// whose slot stays the same place whatever is stored in it.
    fn names_it_goes_through(&self) -> Vec<Binding> {
        let (holder, index) = match self {
            HirLValue::Field { receiver, .. } => (receiver, None),
            HirLValue::Index { receiver, idx, .. } => (receiver, Some(idx.as_ref())),
            HirLValue::Deref(pointer) => (pointer, None),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => return Vec::new(),
        };
        let root = match holder.lies_in_a_binding() {
            true => None,
            false => holder.root_binding(),
        };
        holder
            .place_steps()
            .filter_map(PlaceStep::index)
            .chain(index)
            .filter_map(Binding::named_by)
            .chain(root)
            .collect()
    }

    /// The expression that reads this place, when spelling it again runs nothing.
    fn read_kind(&self, ids: &mut NodeIdAllocator) -> Option<HirExprKind> {
        match self {
            HirLValue::Local(local) => Some(HirExprKind::Local(*local)),
            HirLValue::Param(param) => Some(HirExprKind::Param(*param)),
            HirLValue::Field {
                receiver,
                index,
                origin,
                ..
            } => receiver.is_spelled_twice_alike().then(|| {
                HirExprKind::Field(HirFieldExpr::new(
                    receiver.spelled_again(ids),
                    *index,
                    *origin,
                ))
            }),
            HirLValue::Index {
                receiver,
                idx,
                idx_signedness,
                check,
                len_source,
                bytes,
            } => {
                let slot = HirIndexExpr {
                    receiver: receiver.spelled_again(ids),
                    idx: idx.spelled_again(ids),
                    idx_signedness: *idx_signedness,
                    check: *check,
                    len_source: *len_source,
                    bytes: *bytes,
                };
                slot.names_a_stable_slot()
                    .then_some(HirExprKind::Index(slot))
            }
            HirLValue::Deref(_) | HirLValue::Error => None,
        }
    }
}

#[cfg(test)]
#[path = "read_back_tests.rs"]
mod read_back_tests;
