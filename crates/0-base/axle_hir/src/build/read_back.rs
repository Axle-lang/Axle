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
    WriteReach,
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
        if store.value_moves_the_target() {
            return None;
        }
        let place = store.target.read_kind(ids)?;
        Some(HirExpr::new(ids.fresh(), self.span, self.ty.clone(), place))
    }

    /// This expression under node ids of its own, for a second spelling of it.
    fn spelled_again(&self, ids: &mut NodeIdAllocator) -> Box<HirExpr> {
        let mut copy = self.clone();
        id_refresh::refresh_subtree_ids(&mut copy, ids);
        Box::new(copy)
    }
}

impl HirAssignExpr {
    /// `true` when evaluating the value rebinds a name the target is spelled with.
    fn value_moves_the_target(&self) -> bool {
        let index = match &self.target {
            HirLValue::Index { idx, .. } => Binding::named_by(idx),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => return false,
            HirLValue::Field { .. } | HirLValue::Deref(_) => None,
        };
        let names = [self.target.root_binding(), index];
        let mut rebound = Rebound {
            names: &names,
            found: false,
        };
        rebound.visit_expr(&self.value);
        rebound.found
    }
}

/// Looks for a store that rebinds one of `names`.
struct Rebound<'a> {
    names: &'a [Option<Binding>],
    found: bool,
}

impl HirVisit for Rebound<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let written = expr
            .kind
            .write()
            .and_then(|write: ExprWrite<'_>| write.binding(WriteReach::Rebinding));
        self.found |= written.is_some() && self.names.contains(&written);
        walk_hir_expr(self, expr);
    }
}

impl HirLValue {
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
            } => receiver.is_binding_place().then(|| {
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
