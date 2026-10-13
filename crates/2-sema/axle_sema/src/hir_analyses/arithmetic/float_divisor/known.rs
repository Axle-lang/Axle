//! What the flow walk knows about scalar bindings at one program point.
//!
//! Entry: facts are only ever added by a proof the walk made at that point
//! (a literal initialiser, a dominating comparison) and removed by any write to
//! the binding. Exit: a [`KnownValues`] never claims more than every path
//! reaching the point agrees on — [`KnownValues::intersect`] is the only join,
//! and it keeps a fact only when both sides hold it.

use std::collections::{HashMap, HashSet};

use axle_hir::{HirExpr, HirExprKind, HirLValue, LocalId, ParamId};

/// A scalar binding the walk can track: a local or a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Slot {
    Local(LocalId),
    Param(ParamId),
}

impl Slot {
    /// The binding a bare read names, or `None` for any other expression.
    pub(super) fn of_expr(expr: &HirExpr) -> Option<Slot> {
        if let HirExprKind::Local(id) = &expr.kind {
            return Some(Slot::Local(*id));
        }
        if let HirExprKind::Param(id) = &expr.kind {
            return Some(Slot::Param(*id));
        }
        None
    }

    /// The binding a store rebinds. A store into a field, an element or through
    /// a pointer leaves every scalar binding's value alone.
    pub(super) fn of_lvalue(target: &HirLValue) -> Option<Slot> {
        match target {
            HirLValue::Local(id) => Some(Slot::Local(*id)),
            HirLValue::Param(id) => Some(Slot::Param(*id)),
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        }
    }
}

/// The sign of a compile-time constant a binding holds. `NaN` has none, so a
/// `NaN` constant is not representable and gives no fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConstSign {
    Negative,
    Zero,
    Positive,
}

/// Bindings proven non-zero, and bindings holding a constant of known sign.
///
/// Two sets because they answer different questions: a comparison against a
/// constant needs the constant's sign, while a divisor only needs "not zero",
/// which a branch can establish without knowing any constant.
#[derive(Debug, Clone, Default)]
pub(super) struct KnownValues {
    nonzero: HashSet<Slot>,
    signs: HashMap<Slot, ConstSign>,
}

impl KnownValues {
    /// Whether `slot` provably holds a value that is not zero.
    pub(super) fn is_nonzero(&self, slot: Slot) -> bool {
        self.nonzero.contains(&slot)
            || matches!(
                self.signs.get(&slot),
                Some(ConstSign::Negative | ConstSign::Positive)
            )
    }

    /// The constant sign `slot` holds, if it holds a known constant.
    pub(super) fn sign_of(&self, slot: Slot) -> Option<ConstSign> {
        self.signs.get(&slot).copied()
    }

    /// Record that `slot` holds a non-zero value.
    pub(super) fn mark_nonzero(&mut self, slot: Slot) {
        self.nonzero.insert(slot);
    }

    /// Record that `slot` holds a constant of sign `sign`.
    pub(super) fn set_sign(&mut self, slot: Slot, sign: ConstSign) {
        self.signs.insert(slot, sign);
    }

    /// Forget everything known about `slot` — it has been written.
    pub(super) fn kill(&mut self, slot: Slot) {
        self.nonzero.remove(&slot);
        self.signs.remove(&slot);
    }

    /// [`Self::kill`] every slot in `slots`.
    pub(super) fn kill_all(&mut self, slots: &HashSet<Slot>) {
        for slot in slots {
            self.kill(*slot);
        }
    }

    /// What both `self` and `other` know — the state after two paths merge.
    pub(super) fn intersect(&self, other: &KnownValues) -> KnownValues {
        let nonzero = self.nonzero.intersection(&other.nonzero).copied().collect();
        let signs = self
            .signs
            .iter()
            .filter(|(slot, sign)| other.signs.get(slot) == Some(sign))
            .map(|(slot, sign)| (*slot, *sign))
            .collect();
        KnownValues { nonzero, signs }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(id: u32) -> Slot {
        Slot::Local(LocalId::new(id))
    }

    #[test]
    fn test_known_values_sign_implies_nonzero_only_when_not_zero() {
        let mut k = KnownValues::default();
        k.set_sign(local(1), ConstSign::Positive);
        k.set_sign(local(2), ConstSign::Zero);
        assert!(k.is_nonzero(local(1)));
        assert!(!k.is_nonzero(local(2)));
    }

    #[test]
    fn test_known_values_kill_forgets_both_facts() {
        let mut k = KnownValues::default();
        k.mark_nonzero(local(1));
        k.set_sign(local(1), ConstSign::Negative);
        k.kill(local(1));
        assert!(!k.is_nonzero(local(1)));
        assert_eq!(k.sign_of(local(1)), None);
    }

    #[test]
    fn test_known_values_intersect_keeps_only_the_shared_fact() {
        let mut a = KnownValues::default();
        a.mark_nonzero(local(1));
        a.mark_nonzero(local(2));
        a.set_sign(local(3), ConstSign::Positive);
        let mut b = KnownValues::default();
        b.mark_nonzero(local(1));
        b.set_sign(local(3), ConstSign::Negative);
        let both = a.intersect(&b);
        assert!(both.is_nonzero(local(1)));
        assert!(!both.is_nonzero(local(2)));
        assert_eq!(both.sign_of(local(3)), None);
    }
}
