//! Per-node side-effects of the walker — read checks, lvalue
//! writes, and the transfer a call or an allocation performs on its
//! arguments.
//!
//! None recurses; the walker decides traversal order. They inspect and mutate
//! the lattice state and emit diagnostics.
//!
//! A transfer is charged at the **place the value came from**: the binding for a
//! bare place, the field for a field read. A binding is gone afterwards; only the
//! field is, so the object and its other fields stay usable.

use axle_diagnostics::Span;
use axle_hir::{HirCallExpr, HirExpr, HirFieldExpr, HirLValue, PlaceRef, TypeId};

use axle_hir_facts::ownership::param::store_away::outlives_the_binding;
use axle_hir_facts::place::root::{root_binding_of_expr, RootBinding};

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

/// `f(arg)` — for every argument the callee takes, transition the matching
/// binding to `Consumed` (or emit a diagnostic if the argument is currently
/// borrowed). Arguments the callee only reads keep their state.
///
/// The verdict is [`OwnershipFacts::consumes_arg`], which merges what the callee
/// declares with what its body does; a second reading would drift.
///
/// [`OwnershipFacts::consumes_arg`]: axle_hir_facts::ownership::retention::OwnershipFacts::consumes_arg
pub(super) fn apply_call_consume(
    t: &mut Tracker<'_>,
    c: &HirCallExpr,
    span: Span,
    state: &mut State,
) {
    for (i, arg) in c.args.iter().enumerate() {
        let Some(source) = transfer_source(arg) else {
            continue;
        };
        if t.facts.declares_own(&c.target, i) {
            reject_borrow_transfer(t, source.root(), span, state);
        }
        if t.facts.consumes_arg(&c.target, i) {
            apply_transfer(
                t,
                source,
                TransferSite {
                    at: span,
                    value: arg.span,
                },
                state,
            );
        }
    }
}

/// `new Class(args)` — the constructor edge of an allocation, which is not a
/// `Call` and never reaches [`apply_call_consume`]. A constructor can take a
/// buffer into a field, so the caller's binding is dead after the store.
pub(super) fn apply_alloc_consume(
    t: &mut Tracker<'_>,
    alloc: &HirExpr,
    span: Span,
    state: &mut State,
) {
    for arg in t.facts.allocation_ctor_args(alloc) {
        let Some(source) = transfer_source(arg.value) else {
            continue;
        };
        if arg.declared_own {
            reject_borrow_transfer(t, source.root(), span, state);
        }
        if arg.consumes() {
            apply_transfer(
                t,
                source,
                TransferSite {
                    at: span,
                    value: arg.value.span,
                },
                state,
            );
        }
    }
}

/// `place = value` — a store into a location that outlives the binding the
/// value came from **moves** it, so the binding is dead once the store lands.
///
/// `new Wrapper(mine)` is the shape: once the constructor is spliced into the
/// caller, the store it performs (`w.w = mine`) is the only place the transfer is
/// still visible, and a read of `mine` afterwards reads a buffer the wrapper's
/// teardown frees — a silent miscompile. A field source (`w2.w = h.buf`) is the
/// same transfer one step out: the store vacates the field.
///
/// The verdict is [`OwnershipFacts::store_consumes`], the rung the call path
/// reads. No borrow-transfer counterpart: a *borrowed* value stored into a field
/// is `borrow_escape`'s refusal (E0513), so this shape adds only the later read.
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
    let Some(source) = transfer_source(value) else {
        return;
    };
    apply_transfer(
        t,
        source,
        TransferSite {
            at: span,
            value: value.span,
        },
        state,
    );
}

/// The two source locations a transfer names.
///
/// `at` is the expression performing the transfer (call, allocation, store) and
/// is what a transferred **binding** reports. `value` is the operand read from
/// and is what a transferred **field** reports, so the diagnostic is about the
/// value that went, not the allocation that received it.
struct TransferSite {
    at: Span,
    value: Span,
}

/// Where a transferred value is taken from.
enum TransferSource {
    /// A bare place: the binding itself leaves.
    Binding(BindingKey),
    /// A field of a binding: only the field leaves.
    Field(FieldPath),
    /// A field read through a step the lattice does not key (an element, a tuple
    /// slot, a chain past the bound). Nothing is charged, but the binding still
    /// answers the `own`-from-borrow test.
    UnkeyedField(BindingRoot),
}

impl TransferSource {
    /// The binding the value is taken out of; a borrow is a claim about it, not
    /// about one of its fields.
    fn root(&self) -> BindingKey {
        match self {
            TransferSource::Binding(key) => *key,
            TransferSource::Field(path) => path.root.key(),
            TransferSource::UnkeyedField(root) => root.key(),
        }
    }
}

/// The place a stored value is taken **from** — the binding itself for a bare
/// place, the field for a field projection.
///
/// An **element** projection is deliberately not followed: an array's per-slot
/// teardown is emitted only when nothing outside the binding reaches its
/// objects, so `dst[0] = src[0]` abandons rather than double-releases and reading
/// `src` is legal (`owned_class_element_aliased_between_buffers`).
///
/// A global, a scoped path, `self` or a tuple slot leaves the transfer uncharged
/// here; a transfer out of a field of `self` is refused at its write
/// (`ownership::receiver_move`, E0765).
fn transfer_source(value: &HirExpr) -> Option<TransferSource> {
    let place = value.as_place()?;
    match place {
        PlaceRef::Local(_) | PlaceRef::Param(_) => key_of(place).map(TransferSource::Binding),
        PlaceRef::Field(f) | PlaceRef::SafeField(f) => {
            field_path_of(&f.receiver, f.origin, f.index)
                .map(TransferSource::Field)
                .or_else(|| {
                    root_binding_of_expr(&f.receiver)
                        .map(|r| TransferSource::UnkeyedField(root_of(r)))
                })
        }
        PlaceRef::Global(_)
        | PlaceRef::ScopedPath { .. }
        | PlaceRef::SelfExpr
        | PlaceRef::Index(_)
        | PlaceRef::TupleAccess { .. } => None,
    }
}

/// Charge the transfer to the place it came from, and report the one misuse
/// the call path cannot: a value handed on twice.
fn apply_transfer(
    t: &mut Tracker<'_>,
    source: TransferSource,
    site: TransferSite,
    state: &mut State,
) {
    match source {
        TransferSource::Binding(key) => consume_binding(t, key, site.at, state),
        TransferSource::Field(path) => charge_field(t, path.place, site.value, state),
        TransferSource::UnkeyedField(_) => {}
    }
}

/// Charge a field whose value left, at the span of the transfer that took it.
///
/// A field already charged is a second transfer, reported rather than charged
/// again; the first span stays.
fn charge_field(t: &mut Tracker<'_>, place: BindingKey, span: Span, state: &mut State) {
    if matches!(state.get(place), Some(BindingState::Consumed { .. })) {
        let name = t.name_of(place);
        t.errors.push(SemanticError::use_after_consume(&name, span));
        return;
    }
    state.set(place, BindingState::Consumed { at: span });
}

/// The two keys a field projection stands for: the binding it is read out of,
/// and the field place itself.
///
/// The root answers the `own`-from-borrow test. The place answers every
/// transition, since a field carries its own liveness; charging the root would
/// refuse an object refilled field by field. The place is the whole chain
/// ([`FieldChain`]), so `a.b.buf` and `a.c.buf` differ.
#[derive(Clone, Copy)]
struct FieldPath {
    root: BindingRoot,
    chain: FieldChain,
    place: BindingKey,
}

/// `receiver.owner::index` as a [`FieldPath`], or `None` when the chain is not
/// one this lattice keys ([`FieldChain::of`]).
fn field_path_of(receiver: &HirExpr, owner: TypeId, index: u32) -> Option<FieldPath> {
    let (root, chain) = FieldChain::of(receiver, owner, index)?;
    Some(FieldPath {
        root,
        chain,
        place: BindingKey::Field { root, chain },
    })
}

/// The root slot of a projection chain, as the binding it is.
fn root_of(root: RootBinding) -> BindingRoot {
    match root {
        RootBinding::Local(id) => BindingRoot::Local(id),
        RootBinding::Param(id) => BindingRoot::Param(id),
    }
}

/// E0504 — a borrow handed to a parameter that asked for ownership.
///
/// The state is left alone: consuming a binding the caller never owned would
/// cascade a second diagnostic.
fn reject_borrow_transfer(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &mut State) {
    if !matches!(state.get(key), Some(BindingState::LiveBorrow)) {
        return;
    }
    let name = t.name_of(key);
    t.errors.push(SemanticError::own_from_borrow(&name, span));
}

/// Charge a transfer that takes a `match` binder's value, and report the one
/// misuse no field charge can see.
///
/// The binder is a projection of the scrutinee's payload, not a copy: the arm
/// `Slot::Full(g)` loads the union field into `g`, and the scrutinee's own
/// tag-keyed `DropEnumPayload` still releases it at scope exit. Handing `g` to a
/// new owner therefore gives one allocation two releasers — the receiver and the
/// enum — and the enum's teardown cannot be suppressed without modelling a
/// partial move of the scrutinee. Reporting it as the field transfer it is
/// (E0502) is what keeps the transfer from compiling.
///
/// Returns `true` when the key was a scrutinee-owned binder, so the caller does
/// not also charge it as a plain consume: one transfer, one diagnostic.
pub(super) fn charge_scrutinee_owned_binder(
    t: &mut Tracker<'_>,
    key: BindingKey,
    span: Span,
    state: &mut State,
) -> bool {
    if !t.scrutinee_owned_binders.contains(key) {
        return false;
    }
    if !matches!(state.get(key), Some(BindingState::Consumed { .. })) {
        let place = t.name_of(key);
        t.errors
            .push(SemanticError::field_transferred_while_owned(&place, span));
    }
    state.set(key, BindingState::Consumed { at: span });
    true
}

/// The caller's binding does not survive the call — whether the callee declared
/// `own` or the body took possession without declaring it.
///
/// A binding already reported dead is left as it is: one misuse, one diagnostic.
fn consume_binding(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &mut State) {
    if charge_scrutinee_owned_binder(t, key, span, state) {
        return;
    }
    match state.get(key) {
        Some(BindingState::Consumed { .. }) => {
            let name = t.name_of(key);
            t.errors.push(SemanticError::use_after_consume(&name, span));
        }
        Some(BindingState::LiveOwned) => {
            state.set(key, BindingState::Consumed { at: span });
        }
        Some(BindingState::LiveBorrow)
        | Some(BindingState::Dropped { .. })
        | Some(BindingState::MaybeConsumed { .. })
        | None => {}
    }
}

/// `target = …` — rebind the lvalue to `LiveOwned`. A Local / Param assignment
/// restores liveness and drops the fields the old object had charged. A **field**
/// write stops the field being the place a moved value left, so an object
/// refilled field by field stays whole. An Index / Deref write mutates through a
/// pointer into a place outliving the binding and restores nothing.
pub(super) fn apply_lvalue_write(lv: &HirLValue, state: &mut State) {
    match lv {
        HirLValue::Local(id) => {
            let key = BindingKey::Local(id.0);
            state.forget_field_keys(BindingRoot::Local(id.0));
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
                    | BindingState::MaybeConsumed { .. },
                )
                | None => BindingState::LiveOwned,
            };
            state.forget_field_keys(BindingRoot::Param(id.0));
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
        // A write through a pointer restores no binding's liveness.
        HirLValue::Index { .. } | HirLValue::Deref(_) | HirLValue::Error => {}
    }
}

/// The [`BindingKey`] of a `Local` / `Param` expression; `None` for compound
/// shapes, which have no single tracked binding.
pub(super) fn key_of(place: PlaceRef) -> Option<BindingKey> {
    // Enumerated: a new `PlaceRef` falling through to `None` would silently
    // disarm every consumer, the E0514 `free(borrowed_param)` gate included.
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
