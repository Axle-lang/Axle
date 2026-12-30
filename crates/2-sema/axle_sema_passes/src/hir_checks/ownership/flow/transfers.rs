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

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind, HirLValue, HirMatch, PlaceRef};
use axle_hir::pattern::HirPattern;
use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::ConstructorArgument;

use super::dependents;
use super::diagnostics::{field_path_of, key_of, FieldPath};
use super::gifts::{end_other_names, reject_second_gift, Gift, NewOwner};
use super::one_site::OneSite;
use super::state::{BindingKey, BindingState, State};
use super::tracker::Tracker;
use crate::error::SemanticError;

/// One argument of a call, a `new` or a `super(..)`, and what becomes of it there.
struct HandedArgument<'e> {
    value: &'e HirExpr,
    /// The parameter is written `own`.
    declared_own: bool,
    /// Who takes the argument, `None` when it is only read.
    new_owner: Option<NewOwner>,
}

impl HandedArgument<'_> {
    /// The binding an `own` argument is read out of, through any field or element: the
    /// gift is refused when this function only borrows it. A number, a text or a counted
    /// handle read from a slot is copied, and the slot keeps its own.
    fn binding_it_may_not_take(&self, program: &HirProgram) -> Option<BindingKey> {
        let value = self.value.peel_object_casts();
        let is_copied = match value.as_place()? {
            PlaceRef::Index(_) => !dependents::owns_alone(program, &value.ty),
            PlaceRef::Local(_)
            | PlaceRef::Param(_)
            | PlaceRef::Global(_)
            | PlaceRef::Field(_)
            | PlaceRef::SafeField(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::SelfExpr
            | PlaceRef::TupleAccess { .. } => false,
        };
        let is_taken = self.declared_own && !is_copied;
        let root = is_taken.then(|| value.root_binding()).flatten();
        root.map(BindingKey::of_root)
    }
}

/// `f(arg)`, whose value is typed `result`.
///
/// Whether the callee takes an argument is [`OwnershipFacts::consumes_arg`], which merges
/// what the callee declares with what its body does; a second reading would drift.
///
/// [`OwnershipFacts::consumes_arg`]: axle_sema_facts::ownership::retention::OwnershipFacts::consumes_arg
pub(super) fn apply_call_consume(
    t: &mut Tracker<'_>,
    c: &HirCallExpr,
    result: &HirType,
    span: Span,
    state: &mut State,
) {
    let facts = t.facts;
    let new_owner_of = |index: usize| {
        let is_taken = facts.consumes_arg(&c.target, index);
        is_taken.then(|| NewOwner::from_release(facts.releases_arg(&c.target, index, result)))
    };
    let arguments = c.args.iter().enumerate();
    let handed = arguments.map(|(index, value)| HandedArgument {
        value,
        declared_own: facts.declares_own(&c.target, index),
        new_owner: new_owner_of(index),
    });
    hand_over_arguments(t, handed, span, state);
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
    let new_owner_of = |arg: ConstructorArgument<'_>| {
        let released = arg.released_by_constructor();
        arg.consumes().then(|| NewOwner::from_release(released))
    };
    let handed = args.into_iter().map(|arg| HandedArgument {
        value: arg.value,
        declared_own: arg.declared_own,
        new_owner: new_owner_of(arg),
    });
    hand_over_arguments(t, handed, span, state);
}

/// Charge every argument the site at `span` takes to the place it came from, and refuse
/// the ones it may not take. An argument that is only read keeps its state.
fn hand_over_arguments<'e>(
    t: &mut Tracker<'_>,
    arguments: impl Iterator<Item = HandedArgument<'e>>,
    span: Span,
    state: &mut State,
) {
    let mut site = OneSite::at(span);
    for argument in arguments {
        let source = transfer_source(argument.value);
        if let Some(root) = argument.binding_it_may_not_take(t.program) {
            reject_borrow_transfer(t, root, span, state);
        }
        let Some(new_owner) = argument.new_owner else {
            site.lend(argument.value);
            continue;
        };
        let gift = Gift {
            at: span,
            value: argument.value.span,
            new_owner,
        };
        match source {
            Some(source) => site.give(t, source, gift, state),
            None => end_names_of_what_is_handed_through(t, argument.value, gift, state),
        }
    }
    site.refuse_lending_what_it_gave(t, state);
}

/// `eat(own p)` over a struct reaches `eat` through a call that took `p` and gives it back,
/// so `p` is charged by the time `eat` is asked. What `eat` does with the value still ends
/// the names of what `p` held.
fn end_names_of_what_is_handed_through(
    t: &mut Tracker<'_>,
    argument: &HirExpr,
    gift: Gift,
    state: &mut State,
) {
    let handed_through = t.program.argument_given_back_by(argument);
    if let Some(TransferSource::Binding(key)) = handed_through.and_then(transfer_source) {
        end_other_names(t, key, gift, state);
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
pub(super) enum TransferSource {
    /// A bare place: the binding itself leaves.
    Binding(BindingKey),
    /// A field of a binding: only the field leaves.
    Field(FieldPath),
}

/// The place a stored value is taken **from** — the binding itself for a bare
/// place, the field for a field projection.
///
/// An **element** projection is deliberately not followed: an array's per-slot
/// teardown is emitted only when nothing outside the binding reaches its
/// objects, so `dst[0] = src[0]` abandons rather than double-releases and reading
/// `src` is legal (`owned_class_element_aliased_between_buffers`). A field read through an
/// element, or past the depth the lattice keys, is not charged either.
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
            field_path_of(&f.receiver, f.origin, f.index).map(TransferSource::Field)
        }
        PlaceRef::Global(_)
        | PlaceRef::ScopedPath { .. }
        | PlaceRef::SelfExpr
        | PlaceRef::Index(_)
        | PlaceRef::TupleAccess { .. } => None,
    }
}

/// Charge the transfer to the place it came from, then to the object's other
/// names when its new owner releases it.
pub(super) fn apply_transfer(
    t: &mut Tracker<'_>,
    source: TransferSource,
    site: Gift,
    state: &mut State,
) {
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
/// name, under another name of the object it lends, or under the name of a part of it.
///
/// A part read out of a `mut` parameter is left alone: the function may have put another
/// value in its place first (`let k = h.cards[0]; h.cards[0] = new Card(); eat(own k);`).
///
/// The state is left alone: consuming a binding the caller never owned would
/// cascade a second diagnostic.
fn reject_borrow_transfer(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &State) {
    let borrowed = match state.get(key) {
        Some(BindingState::LiveBorrow) => true,
        Some(BindingState::LiveOwned) => {
            let mut names = state.dependents.names_of(key).into_iter();
            let mut holders = state.dependents.owners_of(key).into_iter();
            names.any(|name| t.lent_param(name).is_some())
                || holders.any(|holder| t.is_read_only_param(holder))
        }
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

#[cfg(test)]
mod tests;
