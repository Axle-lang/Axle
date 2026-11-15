//! Reads, writes and the place keys that address a tracked binding.
//!
//! The walker decides traversal order; these are the per-node side-effects that
//! answer "may this place be read" and "does a write put a value back". They
//! inspect the lattice state and emit the read-side diagnostics (E0501, E0505,
//! E0506); what a **transfer** charges the place it took its value from lives in
//! [`super::transfers`], the other half of the same seam.
//!
//! The field-path plumbing is here because both halves address a field place the
//! same way: a binding rooted at a local or a parameter, then the whole chain of
//! fields read out of it, so `a.b.buf` and `a.c.buf` are different places.

use axle_diagnostics::Span;
use axle_hir::{
    HirExpr, HirExprKind, HirFieldExpr, HirIndexExpr, HirLValue, LocalId, PlaceRef, TypeId,
};

use axle_hir_facts::place::root::RootBinding;

use super::field_chain::FieldChain;
use super::state::{BindingKey, BindingRoot, BindingState, State};
use super::tracker::Tracker;
use crate::error::SemanticError;

/// Whether `key` admits a read at `span`; consumed, dropped and maybe-consumed
/// bindings emit their diagnostic. A binding absent from the map is a pre-flow
/// value (a top-level capture).
pub(super) fn check_readable(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &State) {
    let Some(s) = state.get(key) else {
        return;
    };
    match s {
        BindingState::LiveOwned | BindingState::LiveBorrow => {}
        BindingState::Consumed { .. } => {
            let name = t.name_of(key);
            // A `match` binder that took a local's payload leaves that local
            // only partially alive: the slot behind its tag is cleared, so a
            // later binding or read is the move's tail, not an `own` call.
            let moved_by_match = match key {
                BindingKey::Local(id) => {
                    t.scrutinee_owned_binders.scrutinee_moved(LocalId::new(id))
                }
                BindingKey::Param(_) | BindingKey::Field { .. } | BindingKey::Element { .. } => {
                    false
                }
            };
            let released_view = matches!(key, BindingKey::Local(id) if t.element_views.is_view(id));
            let error = if moved_by_match {
                SemanticError::payload_moved_out(&name, span)
            } else if released_view {
                SemanticError::element_view_released(&name, span)
            } else {
                SemanticError::use_after_consume(&name, span)
            };
            t.errors.push(error);
        }
        BindingState::Dropped { .. } => {
            let name = t.name_of(key);
            t.errors.push(SemanticError::use_after_drop(&name, span));
        }
        BindingState::MaybeConsumed { .. } => {
            let name = t.name_of(key);
            t.errors
                .push(SemanticError::conditional_consume(&name, span));
        }
        BindingState::MaybeDropped { .. } => {
            let name = t.name_of(key);
            t.errors.push(SemanticError::conditional_drop(&name, span));
            // The read is the misuse the exit would report a second time, at
            // the first `drop`.
            t.reported_partial_drops.insert(key);
        }
    }
}

/// A read out of a **field**: the same lattice keyed by the field place, reported
/// as the source wrote it (`h.buf`) so the message points at the transfer that
/// vacated it.
pub(super) fn check_field_readable(
    t: &mut Tracker<'_>,
    access: &HirFieldExpr,
    span: Span,
    state: &State,
) {
    if let Some(path) = field_path_of(&access.receiver, access.origin, access.index) {
        check_readable(t, path.place, span, state);
    }
}

/// `target = …` — rebind the lvalue to `LiveOwned`. A Local / Param assignment
/// restores liveness and drops the fields the old object had charged.
///
/// A **field** write stops the field being the place a moved value left, so an
/// object refilled field by field stays whole. An Index / Deref write mutates
/// through a pointer into a place outliving the binding and restores nothing.
pub(super) fn apply_lvalue_write(lv: &HirLValue, state: &mut State) {
    match lv {
        HirLValue::Local(id) => {
            let key = BindingKey::Local(id.0);
            state.forget_field_keys(BindingRoot::Local(id.0));
            state.forget_element_keys(BindingRoot::Local(id.0));
            state.set(key, BindingState::LiveOwned);
        }
        HirLValue::Param(id) => {
            // A write transfers no ownership. A `borrowed`/`mut` param keeps
            // `LiveBorrow` (a later `own`-transfer still trips E0504); only an owned
            // one is restored. A borrowed param never reaches `Consumed`.
            let key = BindingKey::Param(id.0);
            let restored = match state.get(key) {
                Some(BindingState::LiveBorrow) => BindingState::LiveBorrow,
                Some(
                    BindingState::LiveOwned
                    | BindingState::Consumed { .. }
                    | BindingState::Dropped { .. }
                    | BindingState::MaybeDropped { .. }
                    | BindingState::MaybeConsumed { .. },
                )
                | None => BindingState::LiveOwned,
            };
            state.forget_field_keys(BindingRoot::Param(id.0));
            state.forget_element_keys(BindingRoot::Param(id.0));
            state.set(key, restored);
        }
        HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } => {
            if let Some(path) = field_path_of(receiver, *origin, *index) {
                state.forget_fields_inside(path.root, &path.chain);
                state.set(path.place, BindingState::LiveOwned);
            }
        }

        // A store into a slot refills it. A variable index may have refilled
        // any slot of the array, so every slot state of that root is forgotten:
        // the side that errs is a missed diagnostic, never a refused program.
        HirLValue::Index { receiver, idx, .. } => {
            if let Some(root) = element_root_of(receiver) {
                match element_slot(idx) {
                    Some(index) => {
                        state.set(BindingKey::Element { root, index }, BindingState::LiveOwned)
                    }
                    None => state.forget_element_keys(root),
                }
            }
        }

        // A write through a pointer restores no binding's liveness.
        HirLValue::Deref(_) | HirLValue::Error => {}
    }
}

/// The binding an array expression is held in, when it is a bare local or
/// parameter.
pub(super) fn element_root_of(array: &HirExpr) -> Option<BindingRoot> {
    match array.peel_transparent().as_place()? {
        PlaceRef::Local(id) => Some(BindingRoot::Local(id.0)),
        PlaceRef::Param(id) => Some(BindingRoot::Param(id.0)),
        PlaceRef::Global(_)
        | PlaceRef::Field(_)
        | PlaceRef::SafeField(_)
        | PlaceRef::Index(_)
        | PlaceRef::ScopedPath { .. }
        | PlaceRef::SelfExpr
        | PlaceRef::TupleAccess { .. } => None,
    }
}

/// The constant slot an index expression names, `None` for any other index.
pub(super) fn element_slot(idx: &HirExpr) -> Option<i128> {
    match idx.kind {
        HirExprKind::IntLiteral(value) => Some(value),
        _ => None,
    }
}

/// `array[constant]` as the slot place it stands for.
pub(super) fn element_key_of(access: &HirIndexExpr) -> Option<BindingKey> {
    Some(BindingKey::Element {
        root: element_root_of(&access.receiver)?,
        index: element_slot(&access.idx)?,
    })
}

/// The [`BindingKey`] of a `Local` / `Param` expression; `None` for compound
/// shapes, which have no single tracked binding.
pub(super) fn key_of(place: PlaceRef) -> Option<BindingKey> {
    // Enumerated: a new `PlaceRef` falling through to `None` would silently
    // disarm every consumer, the E0514 `drop borrowed_param` gate included.
    match place {
        PlaceRef::Local(id) => Some(BindingKey::Local(id.0)),
        PlaceRef::Param(id) => Some(BindingKey::Param(id.0)),
        // A global outlives every frame; a projection leaves its binding's state unchanged.
        PlaceRef::Global(_)
        | PlaceRef::Field(_)
        | PlaceRef::SafeField(_)
        | PlaceRef::Index(_)
        | PlaceRef::ScopedPath { .. }
        | PlaceRef::SelfExpr
        | PlaceRef::TupleAccess { .. } => None,
    }
}

/// The two keys a field projection stands for: the binding it is read out of,
/// and the field place itself.
///
/// The root answers the `own`-from-borrow test. The place answers every
/// transition, since a field carries its own liveness; charging the root would
/// refuse an object refilled field by field.
///
/// The place is the whole chain ([`FieldChain`]), so `a.b.buf` and `a.c.buf`
/// differ.
#[derive(Clone, Copy)]
pub(super) struct FieldPath {
    pub(super) root: BindingRoot,
    pub(super) chain: FieldChain,
    pub(super) place: BindingKey,
}

/// `receiver.owner::index` as a [`FieldPath`], or `None` when the chain is not
/// one this lattice keys ([`FieldChain::of`]).
pub(super) fn field_path_of(receiver: &HirExpr, owner: TypeId, index: u32) -> Option<FieldPath> {
    let (root, chain) = FieldChain::of(receiver, owner, index)?;
    Some(FieldPath {
        root,
        chain,
        place: BindingKey::Field { root, chain },
    })
}

/// The root slot of a projection chain, as the binding it is.
pub(super) fn root_of(root: RootBinding) -> BindingRoot {
    match root {
        RootBinding::Local(id) => BindingRoot::Local(id),
        RootBinding::Param(id) => BindingRoot::Param(id),
    }
}
