//! The walk from a place to what it is read out of — `a.b[i]` through `a.b`
//! down to `a`.
//!
//! Every question about a place's root rides this one walk: which binding a
//! write reaches ([`HirExpr::root_binding`], [`HirLValue::root_binding`]),
//! whether a field is read out of a refcounted block, whether a read is rooted
//! at a parameter, which field chain a launch argument or a transfer names.
//! Each is a fold over [`HirExpr::place_steps`] that matches [`PlaceStep`]
//! exhaustively, so a projection the walk learns is one every reader has to
//! classify.
//!
//! The place projections (`as_place`) and the memory indirections `Deref` /
//! `AddrOf` are steps; anything else — a binding, `self`, a global, a value —
//! is where the walk stops.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier).

use axle_hir_core::ids::{LocalId, ParamId};

use crate::expr::{
    CaptureSource, HirExpr, HirExprKind, HirFieldExpr, HirIndexExpr, HirLValue, PlaceRef,
};

/// A name of one body that holds a value: a local or a parameter.
///
/// The key a fact about a *name* is filed under — a range proven for it, a
/// null check, the handle it holds, how often it appears. `self`, a global and
/// a field have none: a fact about one of those does not hold across two reads
/// without an alias proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Binding {
    /// A parameter's slot.
    Param(ParamId),
    /// A local's slot.
    Local(LocalId),
}

impl Binding {
    /// The binding `expr` reads bare, or `None` for any other expression —
    /// `self`, a global and a projection included.
    pub fn named_by(expr: &HirExpr) -> Option<Binding> {
        expr.kind.named_binding()
    }

    /// The binding a store to `target` gives a new value, or `None` when the
    /// store writes inside what a name holds.
    pub fn stored_by(target: &HirLValue) -> Option<Binding> {
        match target {
            HirLValue::Local(id) => Some(Binding::Local(*id)),
            HirLValue::Param(id) => Some(Binding::Param(*id)),
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        }
    }

    /// The binding that names the object `value` is: a bare name, or, for a store
    /// read as a value, the name whose object was stored, else the one it was
    /// stored in.
    pub fn naming_object(value: &HirExpr) -> Option<Binding> {
        let HirExprKind::Assign(store) = &value.kind else {
            return Self::named_by(value);
        };
        Self::naming_object(&store.value).or_else(|| Self::stored_by(&store.target))
    }

    /// The binding a closure captures from `source`.
    pub fn captured_from(source: &CaptureSource) -> Option<Binding> {
        match source {
            CaptureSource::Local(id) => Some(Binding::Local(*id)),
            CaptureSource::Param(id) => Some(Binding::Param(*id)),
            CaptureSource::SelfRecv => None,
        }
    }

    /// The local this root is, or `None` for a parameter.
    pub fn local(self) -> Option<LocalId> {
        match self {
            Binding::Local(id) => Some(id),
            Binding::Param(_) => None,
        }
    }
}

impl HirExprKind {
    /// [`Binding::named_by`], for a reader that has not built the node yet.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn named_binding(&self) -> Option<Binding> {
        match self {
            HirExprKind::Local(id) => Some(Binding::Local(*id)),
            HirExprKind::Param(id) => Some(Binding::Param(*id)),
            // A name is one of the two; every other node is a value or a part.
            _ => None,
        }
    }
}

/// One projection between a place and the expression it is read out of.
#[derive(Debug, Clone, Copy)]
pub enum PlaceStep<'a> {
    /// `receiver.field`.
    Field(&'a HirFieldExpr),
    /// `receiver?.field`.
    SafeField(&'a HirFieldExpr),
    /// `receiver[idx]`.
    Index(&'a HirIndexExpr),
    /// `base.N` — a tuple element lives in the tuple's slot.
    TupleElement(&'a HirExpr),
    /// `*pointer`.
    Deref(&'a HirExpr),
    /// `&operand`.
    AddrOf(&'a HirExpr),
}

impl<'a> PlaceStep<'a> {
    /// The index of an element step.
    pub fn index(self) -> Option<&'a HirExpr> {
        match self {
            PlaceStep::Index(access) => Some(&access.idx),
            PlaceStep::Field(_)
            | PlaceStep::SafeField(_)
            | PlaceStep::TupleElement(_)
            | PlaceStep::Deref(_)
            | PlaceStep::AddrOf(_) => None,
        }
    }

    /// The expression this step reads out of, one link closer to the root.
    pub fn inner(self) -> &'a HirExpr {
        match self {
            PlaceStep::Field(field) | PlaceStep::SafeField(field) => &field.receiver,
            PlaceStep::Index(access) => &access.receiver,
            PlaceStep::TupleElement(base) | PlaceStep::Deref(base) | PlaceStep::AddrOf(base) => {
                base
            }
        }
    }
}

/// The projections from a place down to its root, outermost first.
#[derive(Debug, Clone)]
pub struct PlaceSteps<'a> {
    at: &'a HirExpr,
}

impl<'a> PlaceSteps<'a> {
    /// The expression the walk stands on — the root once every step is taken.
    pub fn reached(&self) -> &'a HirExpr {
        self.at
    }

    /// The root the remaining steps lead to.
    pub fn into_root(mut self) -> &'a HirExpr {
        while let Some(step) = self.at.place_step() {
            self.at = step.inner();
        }
        self.at
    }
}

impl<'a> Iterator for PlaceSteps<'a> {
    type Item = PlaceStep<'a>;

    fn next(&mut self) -> Option<PlaceStep<'a>> {
        let step = self.at.place_step()?;
        self.at = step.inner();
        Some(step)
    }
}

impl HirExpr {
    /// The projection `self` is, or `None` when `self` is a root.
    ///
    /// The place projections come through [`HirExpr::as_place`], so a new place
    /// variant breaks this match instead of being taken for a root.
    pub fn place_step(&self) -> Option<PlaceStep<'_>> {
        if let HirExprKind::Deref(inner) = &self.kind {
            return Some(PlaceStep::Deref(inner));
        }
        if let HirExprKind::AddrOf(inner) = &self.kind {
            return Some(PlaceStep::AddrOf(inner));
        }
        match self.as_place()? {
            PlaceRef::Field(field) => Some(PlaceStep::Field(field)),
            PlaceRef::SafeField(field) => Some(PlaceStep::SafeField(field)),
            PlaceRef::Index(access) => Some(PlaceStep::Index(access)),
            PlaceRef::TupleAccess { base, .. } => Some(PlaceStep::TupleElement(base)),
            PlaceRef::Local(_)
            | PlaceRef::Param(_)
            | PlaceRef::Global(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::SelfExpr => None,
        }
    }

    /// Every projection from `self` down to its root, outermost first.
    pub fn place_steps(&self) -> PlaceSteps<'_> {
        PlaceSteps { at: self }
    }

    /// The array whose storage `self`, an array, lies in: `g` for the row `g[0]` of a
    /// `T[N][M]`, and `self` for one that is not a row laid out in another.
    ///
    /// A row that is a buffer of its own (`T[][]`) lies nowhere but in itself.
    pub fn enclosing_array(&self) -> &HirExpr {
        let mut array = self.peel_transparent();
        while array.ty.is_static_array() {
            let HirExprKind::Index(row) = &array.kind else {
                break;
            };
            array = row.receiver.peel_transparent();
        }
        array
    }

    /// The binding the whole chain is read out of, through every projection and
    /// indirection: `a` for `a.b[i]`, `*a.p` and `&a.0`. `None` when the chain
    /// bottoms out on `self`, a global or a value.
    ///
    /// A tuple element is followed to its tuple, so a write through a
    /// pointer-like element (`t.0.x = v`) is charged to `t`. A cast that keeps the
    /// object is followed too: once `o` is tested against `null`, `o.x = v` writes
    /// through a narrowed `o`.
    pub fn root_binding(&self) -> Option<Binding> {
        let mut root = self.place_steps().into_root();
        while let HirExprKind::Cast(cast) = &root.kind {
            if !cast.kind.keeps_the_object() {
                return None;
            }
            root = cast.expr.place_steps().into_root();
        }
        Binding::named_by(root)
    }

    /// The place a coerced receiver or argument writes: `self` without the one
    /// `&` or cast coercion put around it.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub(crate) fn written_under_coercion(&self) -> &HirExpr {
        match &self.kind {
            HirExprKind::AddrOf(inner) => inner,
            HirExprKind::Cast(cast) => &cast.expr,
            // Anything else is the place itself.
            _ => self,
        }
    }
}

impl HirLValue {
    /// The binding a store to this destination reaches through every
    /// projection — [`HirExpr::root_binding`] of its receiver.
    pub fn root_binding(&self) -> Option<Binding> {
        match self {
            HirLValue::Param(id) => Some(Binding::Param(*id)),
            HirLValue::Local(id) => Some(Binding::Local(*id)),
            HirLValue::Field { receiver, .. }
            | HirLValue::Index { receiver, .. }
            | HirLValue::Deref(receiver) => receiver.root_binding(),
            HirLValue::Error => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, HirLenSource, IndexSignedness, LoadAbiAttrs};

    use crate::expr::{HirAssignExpr, HirCastExpr, HirFieldExpr, HirIndexExpr};

    use super::*;

    fn node(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn param(id: u32) -> HirExpr {
        node(HirExprKind::Param(ParamId::new(id)), HirType::I32)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)), HirType::I32)
    }

    fn field_of(receiver: HirExpr) -> HirExpr {
        node(
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(receiver),
                index: FieldIndex::new(0),
                origin: TypeId::new(1),
                load_attrs: LoadAbiAttrs::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
            HirType::I32,
        )
    }

    fn index_of(receiver: HirExpr) -> HirExpr {
        node(
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(local(99)),
                idx_signedness: IndexSignedness::default(),
                check: Default::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
            HirType::I32,
        )
    }

    fn tuple_access_of(base: HirExpr) -> HirExpr {
        node(
            HirExprKind::TupleAccess {
                base: Box::new(base),
                index: FieldIndex::new(0),
            },
            HirType::I32,
        )
    }

    fn cast_of(kind: CastKind, operand: HirExpr) -> HirExpr {
        node(
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(operand),
                to: HirType::I32,
                kind,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
            HirType::I32,
        )
    }

    /// `if (o != null) { o.part.v = 1; }` writes through `o`, narrowed by the test.
    #[test]
    fn test_root_binding_follows_the_casts_that_keep_the_object() {
        let narrowed = || cast_of(CastKind::NullableUnwrap, param(3));
        assert_eq!(field_of(narrowed()).root_binding(), param_root(3));
        assert_eq!(field_of(field_of(narrowed())).root_binding(), param_root(3));
        assert_eq!(index_of(field_of(narrowed())).root_binding(), param_root(3));
        let of_a_part = cast_of(CastKind::NullableUnwrap, field_of(local(2)));
        assert_eq!(field_of(of_a_part).root_binding(), local_root(2));
        let twice = cast_of(
            CastKind::Upcast,
            cast_of(CastKind::NullableUnwrap, local(2)),
        );
        assert_eq!(field_of(twice).root_binding(), local_root(2));
    }

    /// A shared payload is another object than the handle that names it.
    #[test]
    fn test_root_binding_stops_at_a_cast_that_changes_the_object() {
        let payload = cast_of(CastKind::SharedPayload, local(2));
        assert_eq!(field_of(payload).root_binding(), None);
        let number = cast_of(CastKind::IntWidening, local(2));
        assert_eq!(field_of(number).root_binding(), None);
    }

    fn local_root(id: u32) -> Option<Binding> {
        Some(Binding::Local(LocalId::new(id)))
    }

    fn param_root(id: u32) -> Option<Binding> {
        Some(Binding::Param(ParamId::new(id)))
    }

    fn stored(target: HirLValue, value: HirExpr) -> HirExpr {
        node(
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
            HirType::I32,
        )
    }

    #[test]
    fn test_binding_naming_object_of_a_stored_name_is_that_name_through_every_store() {
        let once = stored(HirLValue::Local(LocalId::new(1)), param(2));
        assert_eq!(Binding::naming_object(&once), param_root(2));

        let twice = stored(HirLValue::Local(LocalId::new(3)), once);
        assert_eq!(Binding::naming_object(&twice), param_root(2));
        assert_eq!(Binding::naming_object(&local(4)), local_root(4));
    }

    #[test]
    fn test_binding_naming_object_of_an_unnamed_value_is_the_name_it_was_stored_in() {
        let made = || field_of(local(9));
        let in_local = stored(HirLValue::Local(LocalId::new(1)), made());
        assert_eq!(Binding::naming_object(&in_local), local_root(1));

        let outer = stored(HirLValue::Local(LocalId::new(3)), in_local);
        assert_eq!(Binding::naming_object(&outer), local_root(1));
        assert_eq!(Binding::naming_object(&made()), None);
        assert_eq!(
            Binding::naming_object(&stored(HirLValue::Error, made())),
            None
        );
    }

    /// A write inside what a name holds gives the name no new value.
    #[test]
    fn test_binding_is_a_bare_name_whichever_door_is_asked() {
        assert_eq!(Binding::named_by(&local(3)), local_root(3));
        assert_eq!(Binding::named_by(&param(3)), param_root(3));
        assert_eq!(Binding::named_by(&field_of(local(3))), None);

        let whole = HirLValue::Param(ParamId::new(4));
        let inside = HirLValue::Deref(Box::new(param(4)));
        assert_eq!(Binding::stored_by(&whole), param_root(4));
        assert_eq!(Binding::stored_by(&inside), None);

        let captured = CaptureSource::Local(LocalId::new(5));
        assert_eq!(Binding::captured_from(&captured), local_root(5));
        assert_eq!(Binding::captured_from(&CaptureSource::SelfRecv), None);
    }

    #[test]
    fn test_root_binding_of_lvalue_local_returns_local() {
        let lv = HirLValue::Local(LocalId::new(3));
        assert_eq!(lv.root_binding(), local_root(3));
    }

    #[test]
    fn test_root_binding_of_lvalue_field_on_local_returns_local() {
        let lv = HirLValue::Field {
            receiver: Box::new(local(7)),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        };
        assert_eq!(lv.root_binding(), local_root(7));
    }

    #[test]
    fn test_root_binding_of_lvalue_index_on_param_returns_param() {
        let lv = HirLValue::Index {
            receiver: Box::new(param(2)),
            idx: Box::new(local(0)),
            idx_signedness: IndexSignedness::default(),
            check: Default::default(),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        };
        assert_eq!(lv.root_binding(), param_root(2));
    }

    #[test]
    fn test_root_binding_of_lvalue_deref_traces_through_inner() {
        let lv = HirLValue::Deref(Box::new(param(5)));
        assert_eq!(lv.root_binding(), param_root(5));
    }

    #[test]
    fn test_root_binding_of_lvalue_error_returns_none() {
        assert_eq!(HirLValue::Error.root_binding(), None);
    }

    #[test]
    fn test_root_binding_of_a_value_returns_none() {
        let lit = node(HirExprKind::IntLiteral(1), HirType::I32);
        assert_eq!(lit.root_binding(), None);
    }

    #[test]
    fn test_root_binding_through_addrof_traces_to_the_operand() {
        let addr = node(HirExprKind::AddrOf(Box::new(local(4))), HirType::I32);
        assert_eq!(addr.root_binding(), local_root(4));
    }

    /// A write through a tuple element (`t.0`) is charged to the tuple, so a
    /// `mut<…>` parameter mutated through `t.0.x = v` is counted as mutated.
    #[test]
    fn test_root_binding_through_a_tuple_element_traces_to_the_tuple() {
        assert_eq!(tuple_access_of(param(8)).root_binding(), param_root(8));
        assert_eq!(
            field_of(tuple_access_of(param(6))).root_binding(),
            param_root(6)
        );
        assert_eq!(
            index_of(tuple_access_of(local(1))).root_binding(),
            local_root(1)
        );
    }

    #[test]
    fn test_root_binding_of_self_returns_none() {
        let this = node(HirExprKind::SelfExpr, HirType::I32);
        assert_eq!(this.root_binding(), None);
    }

    /// The steps come outermost first and stop at the root, which the walk
    /// then stands on.
    #[test]
    fn test_place_steps_run_outermost_first_and_stop_at_the_root() {
        let place = index_of(field_of(local(2)));
        let mut steps = place.place_steps();
        assert!(matches!(steps.next(), Some(PlaceStep::Index(_))));
        assert!(matches!(steps.next(), Some(PlaceStep::Field(_))));
        assert!(steps.next().is_none());
        assert_eq!(Binding::named_by(steps.reached()), local_root(2));
    }

    #[test]
    fn test_place_steps_of_a_bare_binding_are_empty() {
        let bare = local(0);
        assert_eq!(bare.place_steps().count(), 0);
        assert_eq!(bare.root_binding(), local_root(0));
    }
}
