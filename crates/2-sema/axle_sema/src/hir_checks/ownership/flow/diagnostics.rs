//! Per-node side-effects of the walker — read checks, lvalue
//! writes, and the call-arg `own<T>` transfer logic.
//!
//! These functions don't recurse into children; the walker is the
//! one that decides traversal order. They only inspect / mutate
//! the lattice state and emit diagnostics on rule violations.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir::{ContainerMove, FunctionId, HirCallExpr, HirCallTarget, HirLValue, PlaceRef};

use super::state::{BindingKey, BindingState, State};
use super::tracker::Tracker;
use crate::error::SemanticError;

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
        // for mono-owner dispositions — an owned `string` or an owned-class
        // element — never a co-owned `Shared<U>` element, which the caller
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
            // A write mutates *through* the binding; it never transfers
            // ownership. A `borrowed`/`mut` param keeps its `LiveBorrow`
            // contract so a later `own`-transfer still trips E0504 — only
            // an owned param is restored to `LiveOwned` (overwriting a
            // prior consume). A borrowed param never reaches `Consumed`
            // (`own_from_borrow` leaves its state alone), so the current
            // state alone distinguishes the two.
            let key = BindingKey::Param(id.0);
            let restored = match state.get(key) {
                Some(BindingState::LiveBorrow) => BindingState::LiveBorrow,
                _ => BindingState::LiveOwned,
            };
            state.set(key, restored);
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
    // Enumerated, with no wildcard arm: a new `PlaceRef` variant must break
    // this match rather than fall through to `None`. `None` is not a neutral
    // answer here — it is "the lattice does not track this place", which
    // silently disarms every consumer, the `free(borrowed_param)` gate
    // (E0514) included.
    match place {
        PlaceRef::Local(id) => Some(BindingKey::Local(id.0)),
        PlaceRef::Param(id) => Some(BindingKey::Param(id.0)),
        // Not a single binding the lattice tracks: a global outlives every
        // frame, and each compound shape is a projection *through* a binding
        // whose own state the projection does not change.
        PlaceRef::Global(_)
        | PlaceRef::Field(_)
        | PlaceRef::SafeField(_)
        | PlaceRef::Index(_)
        | PlaceRef::ScopedPath { .. }
        | PlaceRef::SelfExpr
        | PlaceRef::TupleAccess { .. } => None,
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
        // A `new Class(..)` allocation has no positional method slot the
        // shared resolver indexes; resolve its ctor by name.
        HirCallTarget::Constructor(class) => t.program.resolve_ctor_fid(*class),
        // `Function` / `Method` (+ everything else → `None`) route through
        // the one canonical positional resolver.
        _ => t.program.resolve_call_fid(target),
    }
}
