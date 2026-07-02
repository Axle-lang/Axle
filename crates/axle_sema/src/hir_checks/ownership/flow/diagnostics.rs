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
use axle_hir::{
    ContainerMove, FunctionId, HirCallExpr, HirCallTarget, HirLValue, HirTypeDef, PlaceRef,
};

/// Check whether `key` is in a state that admits a read at `span`.
/// Emits the matching diagnostic on consumed / dropped /
/// maybe-consumed bindings; bindings absent from the map are
/// pre-flow values (top-level captures), no error.
pub(super) fn check_readable(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &State) {
    let Some(s) = state.get(key) else {
        return;
    };
    match s {
        BindingState::LiveOwned | BindingState::LiveBorrow => {}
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
    // Resolve every statically-known callee shape (Function, Method,
    // Constructor) to its top-level FunctionId so the per-param
    // ownership table drives the consume transitions uniformly.
    // Builtin / Lambda / Import stay best-effort no-ops — they don't
    // carry a HirFunction record we can introspect.
    let Some(fid) = callee_fid(t, &c.target) else {
        return;
    };
    let Some(callee) = t.program.functions.get(fid.0 as usize) else {
        return;
    };
    for (arg, callee_param) in c.args.iter().zip(callee.params.iter()) {
        // A param consumes its argument when it is declared `own<T>`, or when
        // sema's reclaim rewrite stamped it as a move into a move-in owned
        // container slot (`container_move == Consumes`). The latter is stamped
        // only for mono-owner dispositions (`FreeString` today, owned-class
        // later) — never a co-owned `Shared<U>` element, which the caller
        // keeps a reference to.
        let consumes_arg = matches!(callee_param.ownership, OwnershipKind::Owned)
            || matches!(callee_param.container_move, ContainerMove::Consumes);
        if !consumes_arg {
            continue;
        }
        let Some(key) = arg.as_place().and_then(key_of) else {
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
            Some(BindingState::LiveOwned) => {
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
pub(super) fn key_of(place: PlaceRef) -> Option<BindingKey> {
    // Typed by the place family (the caller projects via `as_place`).
    // Exhaustive on `PlaceRef` — a new place variant breaks here.
    match place {
        PlaceRef::Local(id) => Some(BindingKey::Local(id.0)),
        PlaceRef::Param(id) => Some(BindingKey::Param(id.0)),
        _ => None,
    }
}

/// Resolve a [`HirCallTarget`] to the top-level [`FunctionId`]
/// whose `HirFunction::params` carries the per-arg ownership table
/// `apply_call_consume` needs. Returns `None` for Builtin / Lambda
/// / Import (no static signature) and for out-of-range Method /
/// Constructor lookups.
///
/// Method: O(1) via the class' `methods` vec. Constructor: O(F) name
/// lookup via `naming::ctor_of` — runs once per ctor call site in a
/// sema pass, so the linear scan stays well below the cost of
/// threading `TypeIndices` into the tracker.
fn callee_fid(t: &Tracker<'_>, target: &HirCallTarget) -> Option<FunctionId> {
    match target {
        HirCallTarget::Function(fid) => Some(*fid),
        HirCallTarget::Method { class, method } => {
            if let HirTypeDef::Class { methods, .. } = t.program.type_def(*class) {
                methods.get(method.0 as usize).copied()
            } else {
                None
            }
        }
        HirCallTarget::Constructor(class) => {
            let HirTypeDef::Class { name, .. } = t.program.type_def(*class) else {
                return None;
            };
            let qualified = axle_hir::naming::ctor_of(name);
            t.program
                .functions
                .iter()
                .find(|f| f.name == qualified)
                .map(|f| f.id)
        }
        // A trait call resolves to a class body only at the
        // RTTI dispatch site; there is no single static signature to
        // read ownership annotations from here.
        HirCallTarget::TraitMethod { .. } => None,
        HirCallTarget::Builtin(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Lambda(_)
        | HirCallTarget::Import(_) => None,
    }
}
