//! A store of a fresh value into a name whose old value a second name still
//! holds: `let b = a; a = mk();`.
//!
//! The old value has a releaser left — the second name — so the store hands it
//! the release instead of leaking it, and the stored name files the release of
//! its new value through the declaration door, as a `let` of that value would.
//!
//! Served only when one static answer holds on every path: the store is a
//! statement of the stored name's own block, so every exit after it sees the
//! new generation and every exit before it the old one. Any other store keeps
//! the old value with the stored name's filing and leaks what it displaces.
//!
//! Entry: a store `a = v` whose value is not a name, the displaced value not
//! released at the store. Exit: either nothing changed, or the second name
//! holds the old backing's release in its own block and `a` reaches fresh
//! storage filed under the plan the old value had.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use crate::hir_passes::memory::drop_insertion::ledger::rearm::{RearmedName, StoreReach};
use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// Whether the old value's release went to the second name.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum AliasHandoff {
    /// The second name releases the old value, the stored name its new one.
    HandedOn,
    /// Nothing was moved: the store keeps its ordinary verdict.
    Refused,
}

impl Walker<'_> {
    /// Hand the release of the value `target` holds to the second name that
    /// reaches it, ahead of the store of `value`.
    pub(in super::super) fn hand_displaced_to_alias(
        &mut self,
        target: LocalId,
        value: &HirExpr,
    ) -> AliasHandoff {
        let Some(heir) = self.heir_of(target) else {
            return AliasHandoff::Refused;
        };
        let name = Backed::Local(target);
        let (Some(plan), Some(heir_scope)) = (
            self.releases.plan(&name).cloned(),
            self.decl_scope.get(&heir).copied(),
        ) else {
            return AliasHandoff::Refused;
        };
        let Some(site) = self.rearm_site(target, StoreReach::DeclaringBlock) else {
            return AliasHandoff::Refused;
        };
        if !self.scope_is_open(heir_scope) {
            return AliasHandoff::Refused;
        }
        // Withdrawn while `target` still names the old backing, so the heir's
        // filing below lands on a backing nobody holds, before the re-arm moves
        // `target` off it.
        let _ = self.releases.withdraw(&name);
        self.drop_scope_entry(target);
        self.file_release_in(heir, None, plan.clone(), heir_scope);
        self.rearm(site, RearmedName::StoredName { target, value }, plan);
        AliasHandoff::HandedOn
    }

    /// The one other name that can take over `target`'s release: `target`
    /// holds it alone, nothing else frees it, and the heir is a plain local of
    /// the same type, unflagged.
    fn heir_of(&self, target: LocalId) -> Option<LocalId> {
        let name = Backed::Local(target);
        let strong = self
            .local_tys
            .get(&target)
            .is_some_and(HirType::is_strong_refcounted);
        let held = self.releases.holder(&name) == Some(&name);
        if strong || !held || self.flag_of(target).is_some() || !self.holds_its_value_alone(target)
        {
            return None;
        }
        let heir = self
            .releases
            .names_reaching(&name)
            .iter()
            .find_map(|other| match other {
                Backed::Local(local) if *local != target => Some(*local),
                Backed::Local(_) | Backed::Param(_) | Backed::Field(..) => None,
            })?;
        let same_type = self.local_tys.get(&heir) == self.local_tys.get(&target);
        (same_type && self.flag_of(heir).is_none()).then_some(heir)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};

    use axle_sema_ownership::ledger::Origin;

    use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan};
    use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
    use crate::hir_passes::memory::drop_insertion::test_support::{owned_buffer, with_walker};
    use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

    /// The re-bound name.
    const STORED: u32 = 0;
    /// The second name declared from it.
    const SECOND: u32 = 1;

    /// `a = null;` into `STORED`: a value no name holds, which no producer
    /// proves this body obtained.
    fn store_null() -> HirExpr {
        let null = HirExpr::new(
            HirNodeId::new(300),
            Span::new(0, 1),
            owned_buffer(),
            HirExprKind::NullLiteral,
        );
        HirExpr::new(
            HirNodeId::new(200),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(STORED)),
                value: Box::new(null),
            }),
        )
    }

    /// `let a = <allocation>; let b = a;` in the innermost block.
    fn declare_pair(w: &mut Walker<'_>) {
        let (stored, second) = (LocalId::new(STORED), LocalId::new(SECOND));
        w.releases
            .originate(Backed::Local(stored), Origin::Acquired);
        assert!(w
            .releases
            .claim(Backed::Local(stored), ReleasePlan::ByType)
            .is_granted());
        w.register_cleanup(stored);
        let displaced = w
            .releases
            .alias(Backed::Local(second), Backed::Local(stored));
        w.honour(displaced);
        for local in [stored, second] {
            w.decl_scope.insert(local, w.current_scope());
            w.local_tys.insert(local, owned_buffer());
        }
    }

    fn pending(w: &Walker<'_>) -> Vec<LocalId> {
        w.exits
            .entries()
            .filter_map(CleanupEntry::released_local)
            .collect()
    }

    /// The store runs on every path of the stored name's block: the second
    /// name releases the old value, and the stored name files its new one
    /// through the declaration door, which grants nothing for a null.
    #[test]
    fn test_store_in_its_own_block_hands_the_old_release_to_the_second_name() {
        with_walker(|w| {
            w.exits.open().expect("a serial is available");
            declare_pair(w);
            let mut out = Vec::new();
            w.reclaim_reassigned_local(&store_null(), Span::new(0, 1), &mut out);
            assert_eq!(pending(w), vec![LocalId::new(SECOND)]);
            let second = Backed::Local(LocalId::new(SECOND));
            assert_eq!(w.releases.holder(&second), Some(&second));
        });
    }

    /// Control: a store in a nested block may be skipped, and the stored name
    /// would then still hold the value the second name releases. Nothing moves.
    #[test]
    fn test_store_in_a_nested_block_keeps_the_release_with_the_stored_name() {
        with_walker(|w| {
            w.exits.open().expect("a serial is available");
            declare_pair(w);
            w.exits.open().expect("a serial is available");
            let mut out = Vec::new();
            w.reclaim_reassigned_local(&store_null(), Span::new(0, 1), &mut out);
            assert_eq!(pending(w), vec![LocalId::new(STORED)]);
        });
    }
}
