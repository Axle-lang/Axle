//! Which values an array slot may take over, because nothing else owns them.
//!
//! ```text
//!  arr[i] = new Node()            made here                 ┐
//!  arr[i] = make()                its callee hands it over  │
//!  arr[i] = t, arr[i] = p         a name nothing else reads │ the slot is the
//!  arr[i] = c ? new A() : make()  every choice is           │ only holder
//!  arr[i] = P { a: new A() }      every part is             │
//!  arr[i] = spawn work()          a task nobody else names  │
//!  arr[i] = null                  nothing to own            ┘
//!
//!  arr[i] = other[j], h.node()    somebody else's: the array is refused
//! ```
//!
//! Entry: the body's names free to be taken over, and what its callees hand back.
//! Exit: one answer for the teardown walk, for the elements of a literal and for the
//! release of a displaced element. It is the answer a field gives of what it stores
//! ([`MoveInPremises`]), and the slot adds only what is particular to an array.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{BufferFill, HirExpr, StorageOrigin};

use axle_sema_facts::ownership::provenance::{MoveInPremises, Premises};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// What one body may move into the slots of its arrays.
pub(super) struct SlotValues<'a> {
    sources: MoveInPremises<'a, CalleeReturns<'a>>,
}

impl<'a> SlotValues<'a> {
    /// A slot takes over `clean_temps` and `own_params` by name, and asks `callees`
    /// about a call.
    pub(super) fn of(
        callees: CalleeReturns<'a>,
        clean_temps: &'a HashSet<LocalId>,
        own_params: &'a HashSet<ParamId>,
    ) -> Self {
        Self {
            sources: MoveInPremises {
                clean_temps,
                own_params,
                literals: callees,
            },
        }
    }

    /// `true` when the slot `value` is written into becomes its only holder, or is
    /// left empty by it.
    ///
    /// An inner array counts as the buffer itself, whatever its own slots hold: the
    /// release of a slot frees that buffer and visits nothing inside it. A row laid out
    /// in the slot is its own slots: the literal that fills it is judged value by value.
    pub(super) fn moves_in(&self, value: &HirExpr) -> bool {
        let stored = value.peel_transparent();
        if stored.is_launch() {
            return true;
        }
        if stored.ty.is_static_array() {
            return self.fills_a_row(stored);
        }
        let origin = stored.storage_origin();
        // The count a new handle starts with is the slot's.
        if matches!(origin, StorageOrigin::SharedObject) {
            return true;
        }
        // A joined text is released by the analysis of strings.
        let released_elsewhere = matches!(origin, StorageOrigin::StringConcat);
        !released_elsewhere && self.sources.provenance_of(value).moves_in()
    }

    /// `true` when `row`, a `T[N]`, is a literal whose every value moves in. Any other
    /// is a copy of slots that keep their objects.
    fn fills_a_row(&self, row: &HirExpr) -> bool {
        match row.buffer_fill() {
            BufferFill::Literal(values) => values.iter().all(|value| self.moves_in(value)),
            BufferFill::Zeroed
            | BufferFill::Awaited
            | BufferFill::LocalRead(_)
            | BufferFill::ParamRead(_)
            | BufferFill::Other => false,
        }
    }

    /// `true` when `local` is a name the body reads for this store alone.
    pub(super) fn takes_local(&self, local: LocalId) -> bool {
        self.sources.of_local(local).moves_in()
    }

    /// `true` when `param` is a value the caller gave up to this store.
    pub(super) fn takes_param(&self, param: ParamId) -> bool {
        self.sources.of_param(param).moves_in()
    }
}

#[cfg(test)]
#[path = "slot_values_tests.rs"]
mod tests;
