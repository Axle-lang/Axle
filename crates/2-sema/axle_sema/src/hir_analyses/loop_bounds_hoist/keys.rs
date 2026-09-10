//! Place identity of candidate arrays + the invalidation predicates.
//!
//! An [`ArrayKey`] names the array a `arr[i]` access indexes: a bare
//! binding (`Local` / `Param`) or a field of one (`self.data`,
//! `obj.field`). Only shapes whose length is stable across a call-free
//! loop and resolvable at the preheader are representable — anything else
//! (a nested field, an index, a call result, a **shared** object) yields
//! `None`, so the access keeps its guard.

use std::collections::HashSet;

use axle_hir::{HirExpr, HirExprKind, HirType};

use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

/// The place identity of a candidate array.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum ArrayKey {
    Local(u32),
    Param(u32),
    /// `base.field` — the field is identified by its owning place and index.
    Field {
        base: FieldBase,
        index: u32,
    },
}

/// The place a field array hangs off — the method receiver (`self.data`) or
/// a bound object (`obj.data`). Each is stable across a call-free loop.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum FieldBase {
    SelfExpr,
    Local(u32),
    Param(u32),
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
        HirExprKind::Local(id) => Some(ArrayKey::Local(id.0)),
        HirExprKind::Param(id) => Some(ArrayKey::Param(id.0)),
        HirExprKind::Field(f) => field_base(&f.receiver).map(|base| ArrayKey::Field {
            base,
            index: f.index,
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
/// avoids relying on that for soundness at all.
pub(super) fn field_base(receiver: &HirExpr) -> Option<FieldBase> {
    if matches!(receiver.ty, HirType::HeapShared(_) | HirType::HeapWeak(_)) {
        return None;
    }
    match &receiver.kind {
        HirExprKind::SelfExpr => Some(FieldBase::SelfExpr),
        HirExprKind::Local(id) => Some(FieldBase::Local(id.0)),
        HirExprKind::Param(id) => Some(FieldBase::Param(id.0)),
        _ => None,
    }
}

/// The non-negative literal an expression evaluates to, seeing through a
/// value-preserving `IntWidening` cast (`0 as i64` is still `0`). `None`
/// when the expression is not a literal `>= 0`. A truncating cast is NOT
/// peeled: `129 as i8` is `-127`, unreadable from the pre-cast literal.
pub(super) fn nonneg_literal(expr: &HirExpr) -> Option<i128> {
    match &expr.kind {
        // The widening peel is this caller's own premise — a value-preserving
        // cast — applied *before* the question. The question itself goes to the
        // one reader, so "is this literal >= 0" has a single answer in sema.
        HirExprKind::Cast(c) if matches!(c.kind, axle_hir::CastKind::IntWidening) => {
            nonneg_literal(&c.expr)
        }
        _ => literal_proves_nonneg(expr),
    }
}

/// Whether `key`'s length may have changed in the body: the place itself
/// was reassigned / address-taken, or — for a field array — its base
/// binding was reassigned (which swaps the whole object, and with it the
/// field). A `self`-based field is stable (the receiver is never reassigned).
pub(super) fn is_mutated(key: &ArrayKey, mutated: &HashSet<ArrayKey>) -> bool {
    if mutated.contains(key) {
        return true;
    }
    match key {
        ArrayKey::Field {
            base: FieldBase::Local(id),
            ..
        } => mutated.contains(&ArrayKey::Local(*id)),
        ArrayKey::Field {
            base: FieldBase::Param(id),
            ..
        } => mutated.contains(&ArrayKey::Param(*id)),
        _ => false,
    }
}

/// Whether the array (or a field array's base) is declared inside the loop
/// body — a per-iteration binding that does not exist at the preheader.
pub(super) fn declared_in_body(key: &ArrayKey, declared: &HashSet<u32>) -> bool {
    match key {
        ArrayKey::Local(id)
        | ArrayKey::Field {
            base: FieldBase::Local(id),
            ..
        } => declared.contains(id),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_field_is_stable_when_only_base_locals_mutate() {
        let key = ArrayKey::Field {
            base: FieldBase::SelfExpr,
            index: 0,
        };
        let mut mutated = HashSet::new();
        mutated.insert(ArrayKey::Local(9));
        assert!(!is_mutated(&key, &mutated));
        mutated.insert(key);
        assert!(is_mutated(&key, &mutated));
    }

    #[test]
    fn local_field_invalidated_when_its_base_is_reassigned() {
        let key = ArrayKey::Field {
            base: FieldBase::Local(3),
            index: 1,
        };
        let mut mutated = HashSet::new();
        mutated.insert(ArrayKey::Local(3));
        assert!(is_mutated(&key, &mutated));
    }

    #[test]
    fn local_field_disqualified_when_base_declared_in_body() {
        let key = ArrayKey::Field {
            base: FieldBase::Local(5),
            index: 0,
        };
        let mut declared = HashSet::new();
        declared.insert(5u32);
        assert!(declared_in_body(&key, &declared));
        let self_key = ArrayKey::Field {
            base: FieldBase::SelfExpr,
            index: 0,
        };
        assert!(!declared_in_body(&self_key, &declared));
    }
}
