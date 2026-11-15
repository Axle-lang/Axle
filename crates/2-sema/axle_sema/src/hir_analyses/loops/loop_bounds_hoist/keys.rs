//! Place identity of candidate arrays + the invalidation predicates.
//!
//! An [`ArrayKey`] names the array a `arr[i]` access indexes: a bare
//! binding (`Local` / `Param`) or a field reached through any chain of
//! those (`self.data`, `obj.field`, `rows.luma.samples`).
//!
//! Only shapes whose length is stable across a call-free loop and resolvable at
//! the preheader are representable — anything else (an index, a call result, a
//! **shared** object anywhere in the chain) yields `None`, so the access keeps
//! its guard.
//!
//! A binding is identified by name, since nothing else can rebind it. A field
//! is not: two receivers may be one object, so a store through either reaches
//! the other, and the invalidation asks after the field's storage
//! ([`FieldSlot`]) rather than the place spelled in the source ([`Mutated`]).

use std::collections::HashSet;
use std::rc::Rc;

use axle_hir::{CastKind, HirExpr, HirExprKind, HirType, LocalId, ParamId, TypeId};

use super::writes::Mutated;
use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

/// The place identity of a candidate array.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum ArrayKey {
    Local(LocalId),
    Param(ParamId),
    /// `base.field` — the field is identified by its owning place and slot.
    Field {
        base: FieldBase,
        slot: FieldSlot,
    },
}

/// A field's storage as its access names it: the receiver's class and the
/// field's position in that class's flattened layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct FieldSlot {
    pub(super) origin: TypeId,
    pub(super) index: u32,
}

/// The place a field array hangs off — the method receiver (`self.data`), a
/// bound object (`obj.data`), or a field of either (`rows.luma`), stored
/// outermost-last. The link is an `Rc` because a key is cloned per candidate
/// and a `Box` chain would clone every level with it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum FieldBase {
    SelfExpr,
    Local(LocalId),
    Param(ParamId),
    /// `base.field` — the same shape one level further out.
    Field(Rc<FieldBase>, FieldSlot),
}

impl FieldBase {
    /// Whether a write in the body may swap the object this chain reaches:
    /// a rebound root binding, or a store to any link's field slot through
    /// any receiver.
    pub(super) fn is_rebound(&self, mutated: &Mutated) -> bool {
        match self {
            // The receiver is never reassigned.
            FieldBase::SelfExpr => false,
            FieldBase::Local(id) => mutated.rebinds(&ArrayKey::Local(*id)),
            FieldBase::Param(id) => mutated.rebinds(&ArrayKey::Param(*id)),
            FieldBase::Field(inner, slot) => mutated.stores_to(*slot) || inner.is_rebound(mutated),
        }
    }

    /// The innermost `Local` a chain starts from, if it starts from one.
    pub(super) fn root_local(&self) -> Option<LocalId> {
        match self {
            FieldBase::Local(id) => Some(*id),
            FieldBase::Field(inner, _) => inner.root_local(),
            FieldBase::SelfExpr | FieldBase::Param(_) => None,
        }
    }
}

/// The [`ArrayKey`] of an **array-typed** place expression, or `None`.
pub(super) fn array_key(expr: &HirExpr) -> Option<ArrayKey> {
    if !expr.ty.is_array() {
        return None;
    }
    place_key(expr)
}

/// The place identity of any `Local` / `Param` / field-of-those expression
/// (array-typed or not) — used both for array candidates (via
/// [`array_key`]) and for checking a loop bound's constituents against the
/// mutated set.
pub(super) fn place_key(expr: &HirExpr) -> Option<ArrayKey> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(ArrayKey::Local(*id)),
        HirExprKind::Param(id) => Some(ArrayKey::Param(*id)),
        HirExprKind::Field(f) => field_base(&f.receiver).map(|base| ArrayKey::Field {
            base,
            slot: FieldSlot {
                origin: f.origin,
                index: f.index,
            },
        }),
        _ => None,
    }
}

/// The [`FieldBase`] of a field-access receiver, or `None` for a receiver
/// this pass does not model.
///
/// A **shared / weak** receiver (`HeapShared` / `HeapWeak`) is refused:
/// another thread holding the same reference could reassign the field
/// concurrently, and — while an unsynchronised concurrent mutation is
/// already a data race (UB) — keeping the guard on a shared object's array
/// avoids relying on that for soundness at all. Asked at **every level** of
/// the chain.
pub(super) fn field_base(receiver: &HirExpr) -> Option<FieldBase> {
    if matches!(receiver.ty, HirType::HeapShared(_) | HirType::HeapWeak(_)) {
        return None;
    }
    match &receiver.kind {
        HirExprKind::SelfExpr => Some(FieldBase::SelfExpr),
        HirExprKind::Local(id) => Some(FieldBase::Local(*id)),
        HirExprKind::Param(id) => Some(FieldBase::Param(*id)),
        HirExprKind::Field(f) => Some(FieldBase::Field(
            Rc::new(field_base(&f.receiver)?),
            FieldSlot {
                origin: f.origin,
                index: f.index,
            },
        )),
        _ => None,
    }
}

/// The non-negative literal an expression evaluates to, seeing through a
/// value-preserving `IntWidening` cast (`0 as i64` is still `0`). `None`
/// when the expression is not a literal `>= 0`. A truncating cast is NOT
/// peeled: `129 as i8` is `-127`, unreadable from the pre-cast literal.
pub(crate) fn nonneg_literal(expr: &HirExpr) -> Option<i128> {
    match &expr.kind {
        // The widening peel is this caller's own premise — a value-preserving
        // cast — applied *before* the question. The question itself goes to the
        // one reader, so "is this literal >= 0" has a single answer in sema.
        HirExprKind::Cast(c) if matches!(c.kind, CastKind::IntWidening) => nonneg_literal(&c.expr),
        _ => literal_proves_nonneg(expr),
    }
}

/// Whether `key`'s length may have changed in the body: the binding was
/// reassigned / address-taken, or — for a field array — its slot or any link
/// of the chain it hangs off was stored to, through any receiver
/// ([`FieldBase::is_rebound`]).
pub(super) fn is_mutated(key: &ArrayKey, mutated: &Mutated) -> bool {
    match key {
        ArrayKey::Local(_) | ArrayKey::Param(_) => mutated.rebinds(key),
        ArrayKey::Field { base, slot } => mutated.stores_to(*slot) || base.is_rebound(mutated),
    }
}

/// Whether the array (or the root of the field chain it hangs off) is
/// declared inside the loop body — a per-iteration binding that does not
/// exist at the preheader.
pub(super) fn declared_in_body(key: &ArrayKey, declared: &HashSet<LocalId>) -> bool {
    match key {
        ArrayKey::Local(id) => declared.contains(id),
        ArrayKey::Field { base, .. } => base.root_local().is_some_and(|id| declared.contains(&id)),
        ArrayKey::Param(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_analyses::loop_bounds_hoist::writes::ClassFamilies;
    use axle_diagnostics::Span;
    use axle_hir::{ArraySize, HirCastExpr, HirNodeId};

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn cast(inner: HirExpr, to: HirType, kind: CastKind) -> HirExpr {
        expr(
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(inner),
                to,
                kind,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        )
    }

    fn slot(origin: u32, index: u32) -> FieldSlot {
        FieldSlot {
            origin: TypeId::new(origin),
            index,
        }
    }

    #[test]
    fn test_is_mutated_self_field_with_only_base_locals_mutated_is_stable() {
        let key = ArrayKey::Field {
            base: FieldBase::SelfExpr,
            slot: slot(1, 0),
        };
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Local(LocalId::new(9)));
        assert!(!is_mutated(&key, &mutated));
        mutated.record(key.clone());
        assert!(is_mutated(&key, &mutated));
    }

    #[test]
    fn test_is_mutated_nested_field_enclosing_field_reassigned_is_invalidated() {
        let key = ArrayKey::Field {
            base: FieldBase::Field(Rc::new(FieldBase::Local(LocalId::new(3))), slot(1, 7)),
            slot: slot(2, 2),
        };
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        // Rebinding `rows.luma` swaps the object `.samples` was read from.
        mutated.record(ArrayKey::Field {
            base: FieldBase::Local(LocalId::new(3)),
            slot: slot(1, 7),
        });
        assert!(is_mutated(&key, &mutated));
    }

    #[test]
    fn test_is_mutated_local_field_base_reassigned_is_invalidated() {
        let key = ArrayKey::Field {
            base: FieldBase::Local(LocalId::new(3)),
            slot: slot(1, 1),
        };
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Local(LocalId::new(3)));
        assert!(is_mutated(&key, &mutated));
    }

    /// `a.samples[i]` while the body stores `b.samples = short`, `a` and `b`
    /// one object: the store names another receiver but the same storage.
    #[test]
    fn test_is_mutated_field_stored_through_another_receiver_is_invalidated() {
        let key = ArrayKey::Field {
            base: FieldBase::Param(ParamId::new(0)),
            slot: slot(1, 0),
        };
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Field {
            base: FieldBase::Param(ParamId::new(1)),
            slot: slot(1, 0),
        });
        assert!(is_mutated(&key, &mutated));
    }

    #[test]
    fn test_declared_in_body_local_field_base_declared_is_disqualified() {
        let key = ArrayKey::Field {
            base: FieldBase::Local(LocalId::new(5)),
            slot: slot(1, 0),
        };
        let mut declared = HashSet::new();
        declared.insert(LocalId::new(5));
        assert!(declared_in_body(&key, &declared));
        let self_key = ArrayKey::Field {
            base: FieldBase::SelfExpr,
            slot: slot(1, 0),
        };
        assert!(!declared_in_body(&self_key, &declared));
    }

    /// A non-negative literal read through a widening keeps its value; a
    /// truncation of a literal is read from the truncated value, not the literal.
    #[test]
    fn test_nonneg_literal_sees_through_a_widening_but_not_a_truncation() {
        let literal = expr(HirType::I32, HirExprKind::IntLiteral(5));
        let widened = cast(literal.clone(), HirType::I64, CastKind::IntWidening);
        assert_eq!(nonneg_literal(&widened), Some(5));
        let wrapped = cast(
            expr(HirType::I32, HirExprKind::IntLiteral(129)),
            HirType::I8,
            CastKind::IntTruncation,
        );
        assert_eq!(nonneg_literal(&wrapped), None);
    }

    /// A field chain rooted in a local declared by the body is declared with it,
    /// however many links sit between the root and the array.
    #[test]
    fn test_declared_in_body_field_chain_rooted_in_a_declared_local_is_declared() {
        let key = ArrayKey::Field {
            base: FieldBase::Field(Rc::new(FieldBase::Local(LocalId::new(5))), slot(1, 7)),
            slot: slot(2, 0),
        };
        assert!(declared_in_body(&key, &HashSet::from([LocalId::new(5)])));
        assert!(!declared_in_body(&key, &HashSet::new()));
    }

    #[test]
    fn test_is_mutated_param_key_is_answered_by_its_own_id() {
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Param(ParamId::new(1)));
        assert!(is_mutated(&ArrayKey::Param(ParamId::new(1)), &mutated));
        assert!(!is_mutated(&ArrayKey::Param(ParamId::new(2)), &mutated));
    }

    /// Only an array-typed place is an array candidate: a scalar local with the
    /// same binding is not one.
    #[test]
    fn test_array_key_of_a_scalar_local_is_none() {
        let scalar = expr(HirType::I32, HirExprKind::Local(LocalId::new(3)));
        assert!(array_key(&scalar).is_none());
        let array = expr(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(3)),
        );
        assert!(matches!(
            array_key(&array),
            Some(ArrayKey::Local(id)) if id == LocalId::new(3)
        ));
    }

    /// A receiver that is not a binding or a field of one names no place, so a
    /// store through it cannot be recorded against any key.
    #[test]
    fn test_field_base_of_a_non_place_receiver_is_refused() {
        assert!(field_base(&expr(HirType::I32, HirExprKind::IntLiteral(1))).is_none());
        assert!(field_base(&expr(HirType::I32, HirExprKind::Local(LocalId::new(1)))).is_some());
    }
}
