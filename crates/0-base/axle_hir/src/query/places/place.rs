//! The name of a place: what it is rooted at, and the fields read from there.
//!
//! ```text
//!  p                 root p       fields []
//!  self.rows.luma    root self    fields [rows, luma]
//!  a[i].f, g().f     no name: which object the field is read out of is known only
//!                    by running the index or the call
//! ```
//!
//! Two reads of one [`Place`] with nothing written between them give one value.
//! Two places that differ may still be one storage: `a.f` and `b.f` are when `a` and
//! `b` are one object, so a store is asked by its [`FieldSlot`], never by the place it
//! is spelled with.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier).

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::FieldSlot;

use crate::expr::{Binding, HirExpr, HirExprKind, PlaceStep};

/// What a [`Place`] starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlaceRoot {
    /// The method's own object, which nothing reassigns.
    Receiver,
    /// A local or a parameter.
    Name(Binding),
}

impl PlaceRoot {
    /// The root `expr` is, bare.
    pub fn named_by(expr: &HirExpr) -> Option<Self> {
        match matches!(expr.kind, HirExprKind::SelfExpr) {
            true => Some(Self::Receiver),
            false => Binding::named_by(expr).map(Self::Name),
        }
    }

    /// The binding this root is, or `None` for the receiver.
    pub fn binding(self) -> Option<Binding> {
        match self {
            Self::Receiver => None,
            Self::Name(binding) => Some(binding),
        }
    }
}

/// A root and the chain of plain field reads that starts from it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Place {
    /// Where the chain starts.
    pub root: PlaceRoot,
    /// Each field read, the one next to the root first.
    pub fields: Vec<FieldSlot>,
}

impl Place {
    /// The place `expr` reads, or `None` when it reads through anything but fields.
    pub fn read_by(expr: &HirExpr) -> Option<Self> {
        Self::read_through(expr, |_| true)
    }

    /// [`Self::read_by`], refused when a field is read out of an object `admits`
    /// turns down. Every object of the chain is asked, not the last one only.
    pub fn read_through(expr: &HirExpr, admits: impl Fn(&HirExpr) -> bool) -> Option<Self> {
        let mut fields = Vec::new();
        let mut steps = expr.place_steps();
        for step in steps.by_ref() {
            match step {
                PlaceStep::Field(field) if admits(&field.receiver) => fields.push(field.slot()),
                PlaceStep::Field(_)
                | PlaceStep::SafeField(_)
                | PlaceStep::Index(_)
                | PlaceStep::TupleElement(_)
                | PlaceStep::Deref(_)
                | PlaceStep::AddrOf(_) => return None,
            }
        }
        fields.reverse();
        let root = PlaceRoot::named_by(steps.reached())?;
        Some(Self { root, fields })
    }

    /// The local the chain starts from, if it starts from one.
    pub fn root_local(&self) -> Option<LocalId> {
        self.root.binding().and_then(Binding::local)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirFieldExpr;

    const OWNER: TypeId = TypeId::new(1);
    const ROOT: LocalId = LocalId::new(3);
    const OUTER: FieldSlot = FieldSlot {
        origin: OWNER,
        index: FieldIndex::new(4),
    };
    const INNER: FieldSlot = FieldSlot {
        origin: OWNER,
        index: FieldIndex::new(7),
    };

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), HirType::I32, kind)
    }

    fn field_of(receiver: HirExpr, slot: FieldSlot) -> HirExpr {
        node(HirExprKind::Field(HirFieldExpr::new(
            Box::new(receiver),
            slot.index,
            slot.origin,
        )))
    }

    fn local() -> HirExpr {
        node(HirExprKind::Local(ROOT))
    }

    #[test]
    fn test_place_of_a_name_is_its_root_alone() {
        let named = |kind| Place::read_by(&node(kind)).expect("a name is a place");
        let param = named(HirExprKind::Param(ParamId::new(3)));
        let local = named(HirExprKind::Local(ROOT));
        let receiver = named(HirExprKind::SelfExpr);
        assert!([&param, &local, &receiver]
            .iter()
            .all(|p| p.fields.is_empty()));
        assert_ne!(
            param, local,
            "a parameter and a local of one number are two names"
        );
        assert_eq!(local.root_local(), Some(ROOT));
        assert_eq!((param.root_local(), receiver.root_local()), (None, None));
    }

    #[test]
    fn test_place_of_a_chain_lists_its_fields_from_the_root() {
        let place = Place::read_by(&field_of(field_of(local(), OUTER), INNER));
        assert_eq!(
            place,
            Some(Place {
                root: PlaceRoot::Name(Binding::Local(ROOT)),
                fields: vec![OUTER, INNER],
            })
        );
        let reversed = Place::read_by(&field_of(field_of(local(), INNER), OUTER));
        assert_ne!(place, reversed);
    }

    /// The object nearest the root is asked too, however long the chain.
    #[test]
    fn test_place_read_through_asks_every_object_of_the_chain() {
        let chain = field_of(field_of(local(), OUTER), INNER);
        let not_the_root = |object: &HirExpr| !matches!(object.kind, HirExprKind::Local(_));
        let not_a_field = |object: &HirExpr| !matches!(object.kind, HirExprKind::Field(_));
        assert_eq!(Place::read_through(&chain, not_the_root), None);
        assert_eq!(Place::read_through(&chain, not_a_field), None);
        assert!(Place::read_through(&local(), |_| false).is_some());
    }

    #[test]
    fn test_place_of_a_read_through_anything_else_is_none() {
        let pointee = node(HirExprKind::Deref(Box::new(local())));
        let address = node(HirExprKind::AddrOf(Box::new(local())));
        let value = node(HirExprKind::IntLiteral(7));
        for root in [pointee, address, value] {
            assert_eq!(Place::read_by(&root), None);
            assert_eq!(Place::read_by(&field_of(root, INNER)), None);
        }
    }
}
