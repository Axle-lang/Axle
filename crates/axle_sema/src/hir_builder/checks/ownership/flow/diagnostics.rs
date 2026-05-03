//! Per-node side-effects of the walker — read checks, lvalue
//! writes, and the call-arg `own<T>` transfer logic.
//!
//! These functions don't recurse into children; the walker is the
//! one that decides traversal order. They only inspect / mutate
//! the lattice state and emit diagnostics on rule violations.

use super::state::{BindingKey, BindingState, State};
use super::tracker::Tracker;
use crate::error::SemanticError;
use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue};

/// Check whether `key` is in a state that admits a read at `span`.
/// Emits the matching diagnostic on consumed / dropped /
/// maybe-consumed bindings; bindings absent from the map are
/// pre-flow values (top-level captures), no error.
pub(super) fn check_readable(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &State) {
    let Some(s) = state.get(key) else {
        return;
    };
    match s {
        BindingState::LiveOwned | BindingState::LiveBorrow | BindingState::LiveShared => {}
        BindingState::Consumed { .. } => {
            let name = t.name_of(key);
            t.errors.push(SemanticError::use_after_consume(&name, span));
        }
        BindingState::Dropped { .. } => {
            let name = t.name_of(key);
            t.errors.push(SemanticError::use_after_free(&name, span));
        }
        BindingState::MaybeConsumed { .. } => {
            let name = t.name_of(key);
            t.errors
                .push(SemanticError::conditional_consume(&name, span));
        }
    }
}

/// `f(arg)` — for every callee param marked `own<T>`, transition
/// the matching argument binding to `Consumed` (or emit a
/// diagnostic if the argument is currently borrowed). Other
/// ownership kinds leave the arg's state alone.
pub(super) fn apply_call_consume(
    t: &mut Tracker<'_>,
    c: &HirCallExpr,
    span: Span,
    state: &mut State,
) {
    let HirCallTarget::Function(fid) = c.target else {
        return;
    };
    let Some(callee) = t.program.functions.get(fid.0 as usize) else {
        return;
    };
    for (arg, callee_param) in c.args.iter().zip(callee.params.iter()) {
        if !matches!(callee_param.ownership, OwnershipKind::Owned) {
            continue;
        }
        let Some(key) = key_of(arg) else {
            continue;
        };
        match state.get(key) {
            Some(BindingState::LiveBorrow) => {
                let name = t.name_of(key);
                t.errors.push(SemanticError::own_from_borrow(&name, span));
            }
            Some(BindingState::Consumed { .. }) => {
                let name = t.name_of(key);
                t.errors.push(SemanticError::use_after_consume(&name, span));
            }
            Some(BindingState::LiveOwned) | Some(BindingState::LiveShared) => {
                state.set(key, BindingState::Consumed { at: span });
            }
            // Already error-flagged above — leave the state alone so we
            // don't cascade.
            _ => {}
        }
    }
}

/// `target = …` — re-bind the lvalue to `LiveOwned`. Local /
/// Param assignments restore liveness (so a subsequent use is
/// valid even if a prior consume marked the slot Consumed).
/// Field / Index / Deref writes mutate already-live bindings;
/// they don't change the lattice state.
pub(super) fn apply_lvalue_write(lv: &HirLValue, state: &mut State) {
    match lv {
        HirLValue::Local(id) => {
            state.set(BindingKey::Local(id.0), BindingState::LiveOwned);
        }
        HirLValue::Param(id) => {
            // Writing to a param re-binds the local copy — restore Live.
            state.set(BindingKey::Param(id.0), BindingState::LiveOwned);
        }
        // Field / Index / Deref writes are mutations of an already-live
        // binding; they don't change the binding's lattice state.
        _ => {}
    }
}

/// Project a `Local(id)` / `Param(id)` expression to its
/// [`BindingKey`]. Returns `None` for compound shapes (field,
/// index, …) — those don't have a single binding the lattice
/// tracks.
pub(super) fn key_of(expr: &HirExpr) -> Option<BindingKey> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(BindingKey::Local(id.0)),
        HirExprKind::Param(id) => Some(BindingKey::Param(id.0)),
        _ => None,
    }
}
