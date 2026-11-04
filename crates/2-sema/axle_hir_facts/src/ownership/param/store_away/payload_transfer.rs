//! A `match` arm that yields its own payload binder hands the payload out of
//! the scrutinee, so the callee takes sole possession of it.

use std::collections::BTreeSet;

use axle_hir::{HirExprKind, HirMatch, HirPattern};

use crate::place::alias;

use super::{Keep, Scan};

impl Scan<'_> {
    /// A `match` whose arm value **is one of its own payload binders** hands
    /// that payload out of the scrutinee. When the scrutinee carries a
    /// parameter, the callee takes sole possession of what it yields: the
    /// caller must surrender the enum (it would otherwise release the payload
    /// too), and the value handed back is the caller's to free.
    ///
    /// `Sole`, not `Retained`: this is a transfer the caller may act on, and
    /// the caller side refuses a field argument for it. One arm yielding its
    /// binder is enough — on that path the payload leaves the enum.
    pub(super) fn note_arm_value_transfer(&mut self, m: &HirMatch) {
        let yields_binder = m.arms.iter().any(|arm| {
            let HirPattern::EnumVariant { bindings, .. } = &arm.pattern else {
                return false;
            };
            let HirExprKind::Local(body) = &alias::peel_transparent(&arm.body).kind else {
                return false;
            };
            let owns_payload = self.payload_binders.contains(body);
            owns_payload && bindings.iter().any(|(_, binder)| binder == body)
        });
        if !yields_binder {
            return;
        }
        let mut carried = BTreeSet::new();
        self.params_carried_by(&m.scrutinee, &mut carried);
        for p in carried {
            self.mark_stored(p, Keep::Sole);
        }
    }
}
