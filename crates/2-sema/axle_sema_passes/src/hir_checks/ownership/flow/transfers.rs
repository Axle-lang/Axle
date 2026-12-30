//! What a transfer charges the place it took its value from.
//!
//! A transfer is charged at the **place the value came from**: the binding for
//! a bare place, the field for a field read. A binding is gone afterwards; only
//! the field is, so the object and its other fields stay usable. A name of
//! something else hands that on too: `let c = h.s;` charges `c` and the field it
//! denotes, and `let b = p;` of a borrowed `p` may not be handed on at all
//! ([`super::dependents`]).
//!
//! This is the accumulating half of the walker's per-node side-effects —
//! `f(arg)`, `new Class(arg)`, `place = value` — and the read side lives in
//! [`super::diagnostics`].
//!
//! The E0502 binder case is here too, because it is a transfer the field charge
//! cannot see: a `match` binder projects the scrutinee's union storage rather
//! than owning a copy. A binder the payload-move model took over is exempt; one
//! that is not is reported, and a moving match records the partial move on the
//! scrutinee so every later read of it is refused.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{Binding, HirCallExpr, HirExpr, HirExprKind, HirLValue, HirMatch, PlaceRef};
use axle_hir::pattern::HirPattern;

use axle_sema_facts::ownership::retention::ConstructorArgument;

use super::diagnostics::{field_path_of, key_of, FieldPath};
use super::gifts::{end_other_names, reject_second_gift, Gift, NewOwner};
use super::state::{BindingKey, BindingState, State};
use super::tracker::Tracker;
use crate::error::SemanticError;

/// `f(arg)`, whose value is typed `result` — for every argument the callee
/// takes, transition the matching binding to `Consumed` (or emit a diagnostic if
/// the argument is currently borrowed). Arguments the callee only reads keep
/// their state.
///
/// The verdict is [`OwnershipFacts::consumes_arg`], which merges what the callee
/// declares with what its body does; a second reading would drift.
///
/// [`OwnershipFacts::consumes_arg`]: axle_sema_facts::ownership::retention::OwnershipFacts::consumes_arg
pub(super) fn apply_call_consume(
    t: &mut Tracker<'_>,
    c: &HirCallExpr,
    result: &HirType,
    span: Span,
    state: &mut State,
) {
    let mut charged = ChargedByThisSite::default();
    for (i, arg) in c.args.iter().enumerate() {
        let Some(source) = transfer_source(arg) else {
            continue;
        };
        if t.facts.declares_own(&c.target, i) {
            reject_borrow_transfer(t, source.root(), span, state);
        }
        if t.facts.consumes_arg(&c.target, i) {
            charged.transfer(
                t,
                source,
                Gift {
                    at: span,
                    value: arg.span,
                    new_owner: NewOwner::from_release(t.facts.releases_arg(&c.target, i, result)),
                },
                state,
            );
        }
    }
}

/// `new Class(args)` or `super(args)`: the edge into a constructor, which is not a
/// `Call` and never reaches [`apply_call_consume`]. A constructor can take a
/// buffer into a field, so the caller's binding is dead after the store.
pub(super) fn apply_constructor_consume(
    t: &mut Tracker<'_>,
    args: Vec<ConstructorArgument<'_>>,
    span: Span,
    state: &mut State,
) {
    let mut charged = ChargedByThisSite::default();
    for arg in args {
        let Some(source) = transfer_source(arg.value) else {
            continue;
        };
        if arg.declared_own {
            reject_borrow_transfer(t, source.root(), span, state);
        }
        if arg.consumes() {
            charged.transfer(
                t,
                source,
                Gift {
                    at: span,
                    value: arg.value.span,
                    new_owner: NewOwner::from_release(arg.released_by_constructor()),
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
///
/// The verdict is [`OwnershipFacts::store_consumes`], the rung the call path
/// reads.
///
/// No borrow-transfer counterpart: a *borrowed* value stored into a field is
/// `borrow_escape`'s refusal (E0513), so this shape adds only the later read.
///
/// [`OwnershipFacts::store_consumes`]: axle_sema_facts::ownership::retention::OwnershipFacts::store_consumes
pub(super) fn apply_store_consume(
    t: &mut Tracker<'_>,
    target: &HirLValue,
    value: &HirExpr,
    span: Span,
    state: &mut State,
) {
    if !target.is_memory_place() {
        return;
    }
    if !t.facts.store_consumes(&value.ty) {
        return;
    }
    let Some(source) = transfer_source(value) else {
        return;
    };
    t.store_sites.insert(span);
    apply_transfer(
        t,
        source,
        Gift {
            at: span,
            value: value.span,
            new_owner: NewOwner::MayKeep,
        },
        state,
    );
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
    UnkeyedField(Binding),
}

impl TransferSource {
    /// The binding the value is taken out of; a borrow is a claim about it, not
    /// about one of its fields.
    fn root(&self) -> BindingKey {
        match self {
            TransferSource::Binding(key) => *key,
            TransferSource::Field(path) => BindingKey::of_root(path.root),
            TransferSource::UnkeyedField(root) => BindingKey::of_root(*root),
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
///
/// The place is read through the casts that keep its object: sema widens an
/// argument into a parent-class or nullable parameter with a cast, and the
/// binding under it is the one that gives the object up.
fn transfer_source(value: &HirExpr) -> Option<TransferSource> {
    let place = value.peel_object_casts().as_place()?;
    match place {
        PlaceRef::Local(_) | PlaceRef::Param(_) => key_of(place).map(TransferSource::Binding),
        PlaceRef::Field(f) | PlaceRef::SafeField(f) => {
            field_path_of(&f.receiver, f.origin, f.index)
                .map(TransferSource::Field)
                .or_else(|| f.receiver.root_binding().map(TransferSource::UnkeyedField))
        }
        PlaceRef::Global(_)
        | PlaceRef::ScopedPath { .. }
        | PlaceRef::SelfExpr
        | PlaceRef::Index(_)
        | PlaceRef::TupleAccess { .. } => None,
    }
}

/// The bindings one call or allocation has already taken, so a second argument
/// naming the same binding is a second transfer of it.
///
/// Every argument is read against the state the site was entered with, before
/// any transfer is charged, so `pair(b, b)` reads `b` live twice and the read
/// walk reports nothing. The second hand-over is the misuse, and only the site
/// knows it happened in the same breath: a binding consumed by an *earlier* site
/// is reported at its read, once, and charging it again would say it twice.
#[derive(Default)]
struct ChargedByThisSite {
    keys: Vec<BindingKey>,
}

impl ChargedByThisSite {
    /// Charge `source`, or report it when this site already took the same
    /// binding.
    fn transfer(
        &mut self,
        t: &mut Tracker<'_>,
        source: TransferSource,
        site: Gift,
        state: &mut State,
    ) {
        let TransferSource::Binding(key) = source else {
            apply_transfer(t, source, site, state);
            return;
        };
        if self.keys.contains(&key) {
            let name = t.name_of(key);
            t.errors
                .push(SemanticError::use_after_consume(&name, site.value));
            return;
        }
        apply_transfer(t, TransferSource::Binding(key), site, state);
        if matches!(state.get(key), Some(BindingState::Consumed { at }) if at == site.at) {
            self.keys.push(key);
        }
    }
}

/// Charge the transfer to the place it came from, then to the object's other
/// names when its new owner releases it.
fn apply_transfer(t: &mut Tracker<'_>, source: TransferSource, site: Gift, state: &mut State) {
    match source {
        TransferSource::Binding(key) => {
            if reject_second_gift(t, key, site, state) {
                return;
            }
            consume_binding(t, key, site.at, state);
            charge_fields_named_by(key, site, state);
            end_other_names(t, key, site, state);
        }
        TransferSource::Field(path) => {
            charge_field(path.place, site.value, state);
            end_other_names(t, path.place, site, state);
        }
        TransferSource::UnkeyedField(_) => {}
    }
}

/// Charge every field a transferred binding is another name for.
///
/// `let c = h.s;` copies the field's pointer, not its value, so handing `c` on
/// hands `h.s` on: the new owner releases it, and so does `h` at teardown. The
/// direct spelling `new Other(h.s)` is charged at the field; this is the same
/// transfer read through the local, so both spellings draw the one E0502.
///
/// The field is charged only when this site took the binding. One already
/// consumed or dropped was reported at its read, and charging its field too would
/// say one misuse twice.
fn charge_fields_named_by(key: BindingKey, site: Gift, state: &mut State) {
    let taken_here = matches!(state.get(key), Some(BindingState::Consumed { at }) if at == site.at);
    if !taken_here {
        return;
    }
    let names = state.dependents.names_of(key);
    for place in names.into_iter().filter(BindingKey::is_field) {
        charge_field(place, site.value, state);
    }
}

/// Charge a field whose value left, at the span of the transfer that took it.
///
/// A field already charged stays charged with the first span: the second
/// transfer reads it, and that read is where the walk has already reported it.
fn charge_field(place: BindingKey, span: Span, state: &mut State) {
    if matches!(state.get(place), Some(BindingState::Consumed { .. })) {
        return;
    }
    state.set(place, BindingState::Consumed { at: span });
}

/// E0504 — a borrow handed to a parameter that asked for ownership, under its own
/// name or under another name of the object it lends.
///
/// The state is left alone: consuming a binding the caller never owned would
/// cascade a second diagnostic.
fn reject_borrow_transfer(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &State) {
    let borrowed = match state.get(key) {
        Some(BindingState::LiveBorrow) => true,
        Some(BindingState::LiveOwned) => state
            .dependents
            .names_of(key)
            .into_iter()
            .any(|name| t.lent_param(name).is_some()),
        // Already dead, which its read has reported.
        Some(
            BindingState::Consumed { .. }
            | BindingState::Dropped { .. }
            | BindingState::MaybeConsumed { .. }
            | BindingState::MaybeDropped { .. },
        )
        | None => false,
    };
    if !borrowed {
        return;
    }
    let name = t.name_of(key);
    t.errors.push(SemanticError::own_from_borrow(&name, span));
}

/// Charge the transfer that takes a `match` binder's value, and report the one
/// misuse no field charge can see.
///
/// The binder is a projection of the scrutinee's payload, not a copy: the arm
/// `Slot::Full(g)` loads the union field into `g`, and the scrutinee's own
/// tag-keyed `DropEnumPayload` still releases it at scope exit. Handing `g` to a
/// new owner therefore gives one allocation two releasers — the receiver and the
/// enum.
///
/// A binder `hir_passes::payload_binder_move` took over is absent from this set:
/// sema cleared the union slot for that arm, so the receiver is the only
/// releaser. Every other binder shape is reported as the field transfer it is
/// (E0502), which is what keeps the transfer from compiling.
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

/// Record that a `match` over an enum local has just moved the payload out of
/// that local.
///
/// Flow-sensitive, where the stamp on the local is function-wide: the moving
/// match itself reads the scrutinee *before* the move, and only an arm that
/// hands a stamped binder on performs it.
///
/// Every later read of the local — a second `match`, a pass by value, an
/// argument — then meets `Consumed` and is refused, because the slot behind the
/// value's tag holds null and the binder's new owner already released it.
pub(super) fn note_scrutinee_payload_move(
    t: &Tracker<'_>,
    m: &HirMatch,
    span: Span,
    state: &mut State,
) {
    let HirExprKind::Local(id) = &m.scrutinee.peel_transparent().kind else {
        return;
    };
    if !t.scrutinee_owned_binders.scrutinee_moved(*id) {
        return;
    }
    let moves = m.arms.iter().any(|arm| match &arm.pattern {
        HirPattern::EnumVariant { bindings, .. } => bindings
            .iter()
            .any(|(_, binder)| t.scrutinee_owned_binders.is_taken_over(*binder)),
        _ => false,
    });
    if moves {
        state.set(BindingKey::Local(*id), BindingState::Consumed { at: span });
    }
}

/// The caller's binding does not survive the call — whether the callee declared
/// `own` or the body took possession without declaring it.
///
/// A binding already dead is left as it is. Handing it on a second time reads
/// it, and the read of every argument, constructor operand and stored value is
/// walked before its transfer is charged, so the use after the move has been
/// reported there, at the value: one misuse, one diagnostic.
fn consume_binding(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &mut State) {
    if charge_scrutinee_owned_binder(t, key, span, state) {
        return;
    }
    match state.get(key) {
        Some(BindingState::LiveOwned) => {
            state.set(key, BindingState::Consumed { at: span });
        }
        // A `match` binder has no declaration to seed it, but it is an owned
        // binding for the arm's duration: charge the transfer here so a second
        // hand-over of the same projected pointer is E0501, not silence.
        None if t.scrutinee_owned_binders.is_binder(key) => {
            state.set(key, BindingState::Consumed { at: span });
        }
        Some(BindingState::Consumed { .. })
        | Some(BindingState::LiveBorrow)
        | Some(BindingState::Dropped { .. })
        | Some(BindingState::MaybeDropped { .. })
        | Some(BindingState::MaybeConsumed { .. })
        | None => {}
    }
}
