//! Per-node side-effects of the walker — read checks, lvalue
//! writes, and the transfer a call or an allocation performs on its
//! arguments.
//!
//! These functions don't recurse into children; the walker is the
//! one that decides traversal order. They only inspect / mutate
//! the lattice state and emit diagnostics on rule violations.

use axle_diagnostics::Span;
use axle_hir::{HirCallExpr, HirExpr, HirLValue, PlaceRef, TypeId};

use axle_hir_facts::ownership::param::store_away::outlives_the_binding;
use axle_hir_facts::place::root::{root_binding_of_expr, RootBinding};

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

/// `f(arg)` — for every argument the callee takes, transition the matching
/// binding to `Consumed` (or emit a diagnostic if the argument is currently
/// borrowed). Arguments the callee only reads keep their state.
///
/// The verdict is [`OwnershipFacts::consumes_arg`], not a test on the callee's
/// signature written here: it merges what the callee declares with what its
/// body does, and a second reading of either would drift from it.
///
/// [`OwnershipFacts::consumes_arg`]: axle_hir_facts::ownership::retention::OwnershipFacts::consumes_arg
pub(super) fn apply_call_consume(
    t: &mut Tracker<'_>,
    c: &HirCallExpr,
    span: Span,
    state: &mut State,
) {
    for (i, arg) in c.args.iter().enumerate() {
        let Some(key) = arg.as_place().and_then(key_of) else {
            continue;
        };
        if t.facts.declares_own(&c.target, i) {
            reject_borrow_transfer(t, key, span, state);
        }
        if t.facts.consumes_arg(&c.target, i) {
            consume_binding(t, key, span, state);
        }
    }
}

/// `new Class(args)` — the constructor edge of an allocation, which lowers to
/// an allocation node rather than a `Call` and so never reaches
/// [`apply_call_consume`]. Walking the arguments alone was the whole
/// obligation until a constructor could take a buffer into a field: the
/// caller's binding is dead after that store, and a read of it is a
/// use-after-move.
pub(super) fn apply_alloc_consume(
    t: &mut Tracker<'_>,
    class: TypeId,
    args: &[HirExpr],
    span: Span,
    state: &mut State,
) {
    for (i, arg) in args.iter().enumerate() {
        let Some(key) = stored_binding(arg) else {
            continue;
        };
        if t.facts.ctor_declares_own(class.0, i) {
            reject_borrow_transfer(t, key, span, state);
        }
        if t.facts.ctor_consumes_arg(class.0, i) {
            consume_binding(t, key, span, state);
        }
    }
}

/// `place = value` — a store into a location that outlives the binding the
/// value came from **moves** it, so the binding is dead once the store lands.
///
/// `new Wrapper(mine)` is the shape this exists for. It lowers to an allocation
/// node, and when the constructor is spliced into the caller the store it
/// performs — `w.w = mine` — is the only place the transfer is still visible:
/// the allocation node's argument list is what the splice consumed. A read of
/// `mine` after that store reads a buffer the wrapper's teardown frees, and one
/// release only, so the miscompile is silent — the answer is wrong, not the
/// program.
///
/// The verdict is [`OwnershipFacts::store_consumes`], not a test on the store
/// written here: it is the same rung the call path reads, and a second reading
/// of the value's type would drift from it.
///
/// No `reject_borrow_transfer` counterpart: a *borrowed* value stored into a
/// field is `ownership::borrow_escape`'s refusal (E0513), not a transfer this
/// lattice charges — so the only misuse this shape adds is the read that
/// follows.
///
/// [`OwnershipFacts::store_consumes`]: axle_hir_facts::ownership::retention::OwnershipFacts::store_consumes
pub(super) fn apply_store_consume(
    t: &mut Tracker<'_>,
    target: &HirLValue,
    value: &HirExpr,
    span: Span,
    state: &mut State,
) {
    if !outlives_the_binding(target) {
        return;
    }
    if !t.facts.store_consumes(&value.ty) {
        return;
    }
    if let Some(key) = stored_binding(value) {
        consume_binding(t, key, span, state);
    }
}

/// The binding a stored value is taken **from**: the binding itself when the
/// value is a bare place, and the root binding of the object when it is read
/// out of a **field** (`w.w = h.buf`).
///
/// A field projection is the same transfer one indirection further out, and the
/// root — not the field — is the key because that is the granularity the
/// lattice has. It does not need a finer one: an object whose owned field was
/// moved out is broken whichever of its fields is read next, since its
/// synthesised destructor still releases the value that left. Refusing the read
/// refuses a program that was already a double free at that teardown.
///
/// An **element** projection is deliberately not followed. An array's per-slot
/// teardown is emitted only when nothing outside the binding can reach the
/// objects its slots hold, so `dst[0] = src[0]` abandons the object rather than
/// releasing it twice — reading `src` afterwards is legal, and
/// `owned_class_element_aliased_between_buffers` is the sample that says so.
///
/// A place with no slot behind it — a global, a scoped path, `self` — leaves the
/// transfer uncharged here, as does a tuple slot, whose container releases
/// nothing. A transfer out of a field of `self` is refused where it is written
/// instead (`ownership::receiver_move`, E0765).
///
/// Charging the root is the conservative direction, and it costs one shape: a
/// field write does not restore the binding (`h.buf = malloc<i8>(8)` after the
/// move leaves `h` charged), so an object refilled field by field is refused
/// until the field's own liveness is modelled. Refusing a valid program is
/// visible; a second release at the teardown is not.
fn stored_binding(value: &HirExpr) -> Option<BindingKey> {
    match value.as_place()? {
        PlaceRef::Local(id) => Some(BindingKey::Local(id.0)),
        PlaceRef::Param(id) => Some(BindingKey::Param(id.0)),
        PlaceRef::Field(f) | PlaceRef::SafeField(f) => {
            root_binding_of_expr(&f.receiver).map(key_of_root)
        }
        PlaceRef::Global(_)
        | PlaceRef::ScopedPath { .. }
        | PlaceRef::SelfExpr
        | PlaceRef::Index(_)
        | PlaceRef::TupleAccess { .. } => None,
    }
}

/// The key of a projection chain's root slot.
fn key_of_root(root: RootBinding) -> BindingKey {
    match root {
        RootBinding::Local(id) => BindingKey::Local(id),
        RootBinding::Param(id) => BindingKey::Param(id),
    }
}

/// E0504 — a borrow handed to a parameter that asked for ownership.
///
/// The state is left alone: the error is already reported, and consuming a
/// binding the caller never owned would only cascade a second diagnostic.
fn reject_borrow_transfer(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &mut State) {
    if !matches!(state.get(key), Some(BindingState::LiveBorrow)) {
        return;
    }
    let name = t.name_of(key);
    t.errors.push(SemanticError::own_from_borrow(&name, span));
}

/// The caller's binding does not survive the call — whether the callee declared
/// `own` or the body took possession without declaring it.
///
/// A binding already reported dead is left as it is, so one misuse yields one
/// diagnostic rather than one per subsequent use.
fn consume_binding(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &mut State) {
    match state.get(key) {
        Some(BindingState::Consumed { .. }) => {
            let name = t.name_of(key);
            t.errors.push(SemanticError::use_after_consume(&name, span));
        }
        Some(BindingState::LiveOwned) => {
            state.set(key, BindingState::Consumed { at: span });
        }
        _ => {}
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
