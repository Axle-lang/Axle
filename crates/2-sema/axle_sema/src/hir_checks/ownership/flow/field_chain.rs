//! The field place a transfer is charged to — a binding and the chain of fields
//! read out of it, `n.l.buf` as `n` then `l` then `buf`.
//!
//! The whole chain is the key. Keying on the root and the last field alone
//! folds `n.l.buf` and `n.r.buf` into one place: a transfer out of the first is
//! refused as a second transfer when the other moves, and a refill of the other
//! clears a charge it never answered. The chain is bounded, so the key set a
//! function can produce stays finite.
//!
//! Only field steps are followed. An element step (`arr[i].buf`) is not a place
//! with one owner — the per-slot teardown is emitted only when nothing outside
//! the binding reaches the objects its slots hold — and a tuple slot's
//! container releases nothing; both leave the transfer uncharged, the same
//! answer a global or `self` gets. A chain deeper than [`MAX_FIELD_CHAIN`] is
//! uncharged too: the direction that errs is a missed E0502, never a refusal
//! of a valid program.

use axle_hir::{HirExpr, HirExprKind, PlaceRef, TypeId};

use super::state::BindingRoot;

/// The deepest field chain the lattice keys. A design bound on the key set,
/// not a measurement: a deeper chain is left uncharged.
pub(super) const MAX_FIELD_CHAIN: usize = 4;

/// One field read: the type declaring the field and its index there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct FieldStep {
    pub(super) owner: TypeId,
    pub(super) index: u32,
}

/// The fields read out of a binding, outermost first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct FieldChain {
    steps: [Option<FieldStep>; MAX_FIELD_CHAIN],
}

impl FieldChain {
    /// `receiver.owner::index` as the binding it bottoms out at and the chain
    /// read out of it, or `None` when the chain crosses a step the lattice does
    /// not key (an element, a tuple slot, a global, `self`) or runs deeper than
    /// [`MAX_FIELD_CHAIN`].
    pub(super) fn of(
        receiver: &HirExpr,
        owner: TypeId,
        index: u32,
    ) -> Option<(BindingRoot, FieldChain)> {
        let mut steps = [None; MAX_FIELD_CHAIN];
        steps[0] = Some(FieldStep { owner, index });
        let mut len = 1;
        let mut at = receiver;
        let root = loop {
            if let HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) = &at.kind {
                at = inner;
                continue;
            }
            match at.as_place()? {
                PlaceRef::Local(id) => break BindingRoot::Local(id.0),
                PlaceRef::Param(id) => break BindingRoot::Param(id.0),
                PlaceRef::Field(f) | PlaceRef::SafeField(f) => {
                    // A chain past the bound has no slot left: not keyed.
                    *steps.get_mut(len)? = Some(FieldStep {
                        owner: f.origin,
                        index: f.index,
                    });
                    len += 1;
                    at = &f.receiver;
                }
                PlaceRef::Index(_)
                | PlaceRef::TupleAccess { .. }
                | PlaceRef::Global(_)
                | PlaceRef::ScopedPath { .. }
                | PlaceRef::SelfExpr => return None,
            }
        };
        // Collected innermost first; the key reads outermost first.
        steps[..len].reverse();
        Some((root, FieldChain { steps }))
    }

    /// The field reads, outermost first.
    pub(super) fn steps(&self) -> impl Iterator<Item = FieldStep> + '_ {
        self.steps.iter().map_while(|s| *s)
    }

    /// Whether `self` reads a field **inside** the object `outer` names — a
    /// strictly longer chain that begins with `outer`'s steps. A store to
    /// `outer` puts a new object there, and every such field leaves with the
    /// old one.
    pub(super) fn is_strictly_inside(&self, outer: &FieldChain) -> bool {
        let outer_len = outer.steps().count();
        self.steps().count() > outer_len && self.steps().take(outer_len).eq(outer.steps())
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{AccessBytes, HirFieldExpr, HirNodeId, HirType, LoadAbiAttrs, LocalId};

    use super::*;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn field(receiver: HirExpr, origin: u32, index: u32) -> HirExpr {
        node(HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(receiver),
            index,
            origin: TypeId::new(origin),
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
        }))
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    #[test]
    fn test_field_chain_sibling_sub_objects_are_distinct_places() {
        let left = FieldChain::of(&field(local(0), 1, 0), TypeId::new(2), 0);
        let right = FieldChain::of(&field(local(0), 1, 1), TypeId::new(2), 0);
        assert!(left.is_some());
        assert_ne!(left, right);
    }

    #[test]
    fn test_field_chain_store_to_outer_field_covers_the_inner_one() {
        let (_, inner) = FieldChain::of(&field(local(0), 1, 0), TypeId::new(2), 0).unwrap();
        let (_, outer) = FieldChain::of(&local(0), TypeId::new(1), 0).unwrap();
        assert!(inner.is_strictly_inside(&outer));
        assert!(!outer.is_strictly_inside(&inner));
        assert!(!inner.is_strictly_inside(&inner));
    }

    #[test]
    fn test_field_chain_deeper_than_the_bound_is_not_keyed() {
        let mut receiver = local(0);
        for i in 0..MAX_FIELD_CHAIN as u32 {
            receiver = field(receiver, 1, i);
        }
        assert!(FieldChain::of(&receiver, TypeId::new(1), 0).is_none());
    }
}
