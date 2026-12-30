//! Reading a value for the places it may be: the HIR half of the relation.
//!
//! Entry: the value a declaration or an assignment stores, and the state before
//! it. Exit: the [`Source`]s [`Dependents::rebind`](super::Dependents::rebind) is
//! given, which are the ones a release or a gift of the new name reaches.

use std::collections::HashSet;

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind, PlaceRef};
use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::place::result_sources::Containment;
use axle_sema_facts::place::storage_names::{may_name_storage, StorageName};

use super::super::diagnostics::field_path_of;
use super::super::state::{BindingKey, BindingState, State};
use super::super::tracker::Tracker;
use super::Source;

/// Whether a value typed `ty` is the only owner of what it names: a class or an array,
/// not a counted handle (whose release only lowers a count) and not a value that is
/// copied.
pub(in super::super) fn owns_alone(program: &HirProgram, ty: &HirType) -> bool {
    let handle = ty.peel_nullable();
    may_name_storage(program, ty)
        && !handle.is_strong_refcounted()
        && !matches!(handle, HirType::HeapWeak(_))
}

/// The locals and parameters of `f` whose type [`owns_alone`] what it names.
pub(in super::super) fn owning_bindings(
    program: &HirProgram,
    f: &HirFunction,
) -> HashSet<BindingKey> {
    let locals = f
        .locals
        .iter()
        .filter(|local| owns_alone(program, &local.ty))
        .map(|local| BindingKey::Local(local.id));
    let params = f
        .params
        .iter()
        .filter(|param| owns_alone(program, &param.ty))
        .map(|param| BindingKey::Param(param.id));
    locals.chain(params).collect()
}

/// Record that `binding` was just declared or assigned `value`.
///
/// A declaration without an initialiser states no edge but still ends the ones
/// of what the binding held.
pub(in super::super) fn rebind(
    t: &Tracker<'_>,
    binding: BindingKey,
    value: Option<&HirExpr>,
    state: &mut State,
) {
    let read_from = value
        .filter(|value| !value.ty.is_value_primitive())
        .map(|value| sources_of(t, value))
        .unwrap_or_default();
    let read_from = hand_over_names(binding, read_from, state);
    let sources = match t.owning_bindings.contains(&binding) {
        true => shared_storage(t, read_from),
        false => copied_fields(read_from, state),
    };
    state.dependents.rebind(binding, &sources);
}

/// `let d = back(own c);` gives the object back: `d` takes the place `c` had among
/// its names, since the gift that ended `c` is over.
///
/// Only for a value that may be the **whole** object. One that holds it
/// (`let h = wrap(own c);`) is its new owner, and `c` stays a name given away.
fn hand_over_names(binding: BindingKey, read_from: Vec<Source>, state: &mut State) -> Vec<Source> {
    let mut sources = Vec::with_capacity(read_from.len());
    for source in read_from {
        let came_back = source.place != binding
            && source.held == Containment::Whole
            && matches!(state.get(source.place), Some(BindingState::Consumed { .. }));
        match came_back {
            true => {
                let others = state.dependents.names_of(source.place);
                sources.extend(others.into_iter().map(Source::whole));
                state.dependents.forget_name(source.place);
            }
            false => sources.push(source),
        }
    }
    sources
}

/// The sources a binding that shares storage depends on: every field place, and
/// the bindings that own what they name.
fn shared_storage(t: &Tracker<'_>, mut read_from: Vec<Source>) -> Vec<Source> {
    read_from.retain(|source| source.place.is_field() || t.owning_bindings.contains(&source.place));
    read_from
}

/// The field places a copied value was read out of, straight or through another
/// copy. The copy holds the resource the field holds, so handing it on hands the
/// field on; the bindings themselves are separate values.
fn copied_fields(read_from: Vec<Source>, state: &State) -> Vec<Source> {
    read_from
        .into_iter()
        .filter(|source| source.held == Containment::Whole)
        .flat_map(|source| match source.place.is_field() {
            true => vec![source.place],
            false => state.dependents.names_of(source.place),
        })
        .filter(BindingKey::is_field)
        .map(Source::whole)
        .collect()
}

/// The places whose storage `value` may be. A `cond ? a : b` or a `match` answers
/// for each value it can yield.
fn sources_of(t: &Tracker<'_>, value: &HirExpr) -> Vec<Source> {
    let mut found = Vec::new();
    if value.for_each_value_out(|branch| found.extend(sources_of(t, branch))) {
        return found;
    }
    let leaf = value.peel_casts();
    if let HirExprKind::Call(call) = &leaf.kind {
        return sources_of_result(t, call, &leaf.ty);
    }
    sources_of_place(leaf)
}

/// A call result is whatever its callee may hand back of its arguments.
fn sources_of_result(t: &Tracker<'_>, call: &HirCallExpr, result: &HirType) -> Vec<Source> {
    let arguments = t.sources.named_arguments(t.program, call, result);
    arguments
        .into_iter()
        .flat_map(|(argument, via)| {
            let named = sources_of(t, argument);
            named.into_iter().map(move |source| Source {
                held: via.through(source.held),
                ..source
            })
        })
        .collect()
}

/// A bare binding is the object itself. A field read is that field's object, and
/// lives inside the binding. Anything else read off a binding lives inside it.
fn sources_of_place(leaf: &HirExpr) -> Vec<Source> {
    let root = match StorageName::root_of(leaf) {
        Some(StorageName::Param(id)) => BindingKey::Param(id),
        Some(StorageName::Local(id)) => BindingKey::Local(id),
        Some(StorageName::SelfValue) | None => return Vec::new(),
    };
    match leaf.as_place() {
        Some(PlaceRef::Param(_) | PlaceRef::Local(_)) => vec![Source::whole(root)],
        Some(PlaceRef::Field(f) | PlaceRef::SafeField(f)) => {
            let field = field_path_of(&f.receiver, f.origin, f.index);
            let itself = field.map(|path| Source::whole(path.place));
            itself.into_iter().chain([Source::inside(root)]).collect()
        }
        Some(
            PlaceRef::Global(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::SelfExpr
            | PlaceRef::Index(_)
            | PlaceRef::TupleAccess { .. },
        )
        | None => vec![Source::inside(root)],
    }
}
