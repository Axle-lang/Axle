//! Per-node side-effects of the walker — read checks, lvalue
//! writes, and the transfer a call or an allocation performs on its
//! arguments.
//!
//! These functions don't recurse into children; the walker is the
//! one that decides traversal order. They only inspect / mutate
//! the lattice state and emit diagnostics on rule violations.
//!
//! A transfer is charged at the **place the value came from**: the binding
//! itself for a bare place, the field for a field read. The two differ in what
//! they leave behind — the binding is gone, while only the field is, so the
//! object stays readable and its remaining fields stay usable.

use axle_diagnostics::Span;
use axle_hir::{HirCallExpr, HirExpr, HirFieldExpr, HirLValue, PlaceRef, TypeId};

use axle_hir_facts::ownership::param::store_away::outlives_the_binding;
use axle_hir_facts::place::root::{root_binding_of_expr, RootBinding};

use super::field_chain::FieldChain;
use super::state::{BindingKey, BindingRoot, BindingState, State};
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

/// Check a read out of a **field**: the same lattice, keyed by the field place
/// rather than by the binding under it.
///
/// The read is reported when the field's value already left — named as the
/// source wrote it (`h.buf`) so the message points at the transfer that
/// vacated it rather than at the whole object.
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

/// `new Class(args)` — the constructor edge of an allocation, which lowers to
/// an allocation node rather than a `Call` and so never reaches
/// [`apply_call_consume`]. Walking the arguments alone was the whole
/// obligation until a constructor could take a buffer into a field: the
/// caller's binding is dead after that store, and a read of it is a
/// use-after-move.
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
/// `new Wrapper(mine)` is the shape this exists for. It lowers to an allocation
/// node, and when the constructor is spliced into the caller the store it
/// performs — `w.w = mine` — is the only place the transfer is still visible:
/// the allocation node's argument list is what the splice consumed. A read of
/// `mine` after that store reads a buffer the wrapper's teardown frees, and one
/// release only, so the miscompile is silent — the answer is wrong, not the
/// program. A field source (`w2.w = h.buf`) is the same transfer one
/// indirection out: what the store vacates is the field, and the object it came
/// from still releases it.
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
/// `at` is the expression performing the transfer — the call, the allocation,
/// the store — and is what a transferred **binding** reports, as it always
/// has. `value` is the operand the value is read from, and is what a
/// transferred **field** reports: the field is the place that leaves, where
/// the diagnostic reads as being about the value that went, not about the
/// allocation that received it.
struct TransferSite {
    at: Span,
    value: Span,
}

/// Where a transferred value is taken from.
enum TransferSource {
    /// A bare place — the binding itself leaves.
    Binding(BindingKey),
    /// A field of a binding — only the field leaves; the object stays whole
    /// and keeps releasing nothing that is gone.
    Field(FieldPath),
    /// A field read through a step the lattice does not key — an element, a
    /// tuple slot, a chain past the bound ([`FieldChain::of`]). Nothing is
    /// charged, but the binding under it still answers the `own`-from-borrow
    /// test.
    UnkeyedField(BindingRoot),
}

impl TransferSource {
    /// The binding the value is taken out of — what the `own`-from-borrow test
    /// asks about, since a borrow is a claim about the caller's binding and
    /// not about one of its fields.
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
/// An **element** projection is deliberately not followed. An array's per-slot
/// teardown is emitted only when nothing outside the binding can reach the
/// objects its slots hold, so `dst[0] = src[0]` abandons the object rather than
/// releasing it twice — reading `src` afterwards is legal, and
/// `owned_class_element_aliased_between_buffers` is the sample that says so.
///
/// A place with no slot behind it — a global, a scoped path, `self` — leaves
/// the transfer uncharged here, as does a tuple slot, whose container releases
/// nothing. A transfer out of a field of `self` is refused where it is written
/// instead (`ownership::receiver_move`, E0765).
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
/// A field already charged is a second transfer of one value — the same
/// use-after-move a binding reports — so it is reported rather than charged
/// again, and the first transfer's span is what stays.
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
/// The root answers the `own`-from-borrow test — what the caller owns. The
/// place answers every transition, since a field carries its own liveness: a
/// binding whose field moved out is otherwise whole, and charging the root
/// instead is what refused an object refilled field by field. The root is the
/// binding the chain bottoms out at, and the place is the whole chain
/// ([`FieldChain`]), so `a.b.buf` and `a.c.buf` are two places.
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

/// `target = …` — rebind the lvalue to `LiveOwned`. Local / Param assignments
/// restore liveness (so a subsequent use is valid even if a prior consume
/// marked the slot Consumed), and put a whole object behind the binding, which
/// takes the fields the old one had charged with it. A **field** write puts a
/// value into the field, so the field stops being the place a moved value
/// left — an object refilled field by field stays whole — and a new object
/// there takes the fields charged inside the old one with it. An Index / Deref write
/// mutates through a pointer into a place that outlives the binding, and
/// restores nothing.
pub(super) fn apply_lvalue_write(lv: &HirLValue, state: &mut State) {
    match lv {
        HirLValue::Local(id) => {
            let key = BindingKey::Local(id.0);
            state.forget_field_keys(BindingRoot::Local(id.0));
            state.set(key, BindingState::LiveOwned);
        }
        HirLValue::Param(id) => {
            // A write mutates *through* the binding; it transfers no ownership.
            // A `borrowed`/`mut` param keeps its `LiveBorrow` contract (so a later
            // `own`-transfer still trips E0504); only an owned param is restored
            // to `LiveOwned`. A borrowed param never reaches `Consumed`, so the
            // current state alone tells the two apart.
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
        // An Index / Deref write is a mutation through a pointer into a place
        // that outlives the binding; it restores no binding's liveness.
        HirLValue::Index { .. } | HirLValue::Deref(_) | HirLValue::Error => {}
    }
}

/// Project a `Local(id)` / `Param(id)` expression to its
/// [`BindingKey`]. Returns `None` for compound shapes (field,
/// index, …) — those don't have a single binding the lattice
/// tracks.
pub(super) fn key_of(place: PlaceRef) -> Option<BindingKey> {
    // Enumerated, no wildcard: a new `PlaceRef` must break this match rather
    // than fall through to `None`, which is not neutral — it means "the lattice
    // does not track this place", silently disarming every consumer, the
    // `free(borrowed_param)` gate (E0514) included.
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
