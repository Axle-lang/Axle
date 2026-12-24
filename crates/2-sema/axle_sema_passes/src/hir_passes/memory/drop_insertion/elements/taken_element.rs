//! `return arr[i]` out of a buffer whose slots own objects.
//!
//! The returned object leaves its slot before the teardown runs: the walk binds
//! the slot's value to a temp, empties the slot, releases the buffer with its
//! per-slot walk — which skips the empty slot — and returns the temp. The
//! object then has one name, the caller's.
//!
//! Three readers ask the same shape, and each asks it here:
//!
//! | Reader | Question |
//! |---|---|
//! | `elem_disqualifier` | is this `return` an exposure of the candidate? |
//! | `walk::return_exit` | does this `return` take its object out first? |
//! | `program::returns_fresh` | does the caller own what this path returns? |
//!
//! Only a slot spelled twice to the same place qualifies
//! ([`HirIndexExpr::names_a_stable_slot`]), because the slot is read and then
//! emptied; only a slot of an array the body names itself, since a field's
//! array stays with its holder; and only an object slot, since emptying a slot is
//! storing a null pointer into it.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirIndexExpr};
use axle_hir::program::HirFunction;

use super::param_elements::SoleOwners;

/// A returned value that is one object slot of a bare array name.
pub(in super::super) struct TakenElement<'e> {
    /// The slot read, its array a bare local or parameter.
    pub(in super::super) slot: &'e HirIndexExpr,
}

impl<'e> TakenElement<'e> {
    /// The slot `value` reads, when the value is exactly one stable object
    /// slot.
    pub(in super::super) fn of(value: &'e HirExpr) -> Option<Self> {
        let HirExprKind::Index(slot) = &value.kind else {
            return None;
        };
        let object = matches!(value.ty, HirType::HeapOwned(_));
        let own_array = slot.names_a_slot_of_a_binding() && slot.names_a_stable_slot();
        (object && own_array).then_some(Self { slot })
    }

    /// `true` when some `return` of `f` hands out a stable object slot — the
    /// bodies [`TakenElementOwners`] is worth computing for.
    pub(in super::super) fn any_returned_by(f: &HirFunction) -> bool {
        let mut found = false;
        f.for_each_return_value(|value| {
            found = found || TakenElement::of(value).is_some();
        });
        found
    }

    /// The local the slot's array is, when it is a local.
    pub(in super::super) fn array_local(&self) -> Option<LocalId> {
        match self.slot.receiver.kind {
            HirExprKind::Local(local) => Some(local),
            _ => None,
        }
    }

    /// The parameter the slot's array is, when it is a parameter.
    fn array_param(&self) -> Option<ParamId> {
        match self.slot.receiver.kind {
            HirExprKind::Param(param) => Some(param),
            _ => None,
        }
    }
}

/// Per function, the arrays whose teardown walks their slots — the bindings
/// a `return arr[i]` takes its object out of.
#[derive(Default)]
pub(in crate::hir_passes) struct TakenElementOwners {
    by_function: HashMap<FunctionId, SoleOwners>,
}

impl TakenElementOwners {
    /// `true` when no function takes an object out of a walked array.
    pub(in super::super) fn is_empty(&self) -> bool {
        self.by_function.is_empty()
    }

    /// Record the arrays `function`'s teardown walks.
    pub(in super::super) fn record(&mut self, function: FunctionId, owners: SoleOwners) {
        self.by_function.insert(function, owners);
    }

    /// `true` when `value`, returned by `function`, is an object its teardown
    /// takes out of a walked array: the caller is then its only owner.
    pub(in super::super) fn takes_out(&self, function: FunctionId, value: &HirExpr) -> bool {
        let Some(owners) = self.by_function.get(&function) else {
            return false;
        };
        let Some(taken) = TakenElement::of(value) else {
            return false;
        };
        let walked_local = taken
            .array_local()
            .is_some_and(|local| owners.locals.contains(&local));
        let walked_param = taken
            .array_param()
            .is_some_and(|param| owners.params.contains(&param));
        walked_local || walked_param
    }
}
