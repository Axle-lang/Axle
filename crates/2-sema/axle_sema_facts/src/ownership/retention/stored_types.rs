//! What [`OwnershipFacts`] answers about a **type** rather than a call: whether
//! storing a value of it moves, shares or copies, whether an array of it lays
//! values out in its slots, and whether a value of it can name storage at all.
//!
//! Entry: a `HirType` and the per-`TypeId` tables the facts were built
//! with. Exit: one verdict per question, each leaning the way its doc states
//! when the table does not reach the id.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{Addressed, HirType};

use super::OwnershipFacts;
use crate::ownership::param::keep::{Keep, StoredTypes};

impl OwnershipFacts {
    /// Whether storing a value of type `ty` into a place that outlives the binding
    /// **moves** it, killing the binding. Only [`Keep::Sole`] does: a co-owning
    /// store keeps the caller's reference and a copied value type duplicates no
    /// resource, and consuming on either would reject every `Shared`-storing store.
    ///
    /// The rule is `Keep::of_stored_type`, as `store_away` applies to a
    /// callee's parameter, asked of the *value's type* since a site re-deriving
    /// it from its own shape would be a second opinion.
    pub fn store_consumes(&self, ty: &HirType) -> bool {
        Keep::of_stored_type(ty, self) == Keep::Sole
    }

    /// Whether an array of type `ty` lays a struct or an enum out in each slot,
    /// as opposed to holding a pointer to an object.
    ///
    /// Such an element leaves its slot only as a copy the reader wrote out, so
    /// lending the whole array to a callee that keeps nothing leaves every slot
    /// this array's alone. An id the table does not reach answers `false`: the
    /// lend is then an ordinary appearance, which costs a leak at worst.
    pub fn slots_hold_values(&self, ty: &HirType) -> bool {
        let elem = match ty {
            HirType::Array { elem, .. } => Some(elem.as_ref()),
            other => other.peel_pointer(),
        };
        let Some(HirType::User(id)) = elem else {
            return false;
        };
        self.value_types.get(id.index()).copied().unwrap_or(false)
    }

    /// Whether a value of type `ty` cannot name storage another value owns, so
    /// whatever it was computed from may be released under it: the answer of
    /// [`HirProgram::names_no_storage`](axle_hir::program::HirProgram::names_no_storage),
    /// for the readers that hold the facts and not the program. Both walk the type
    /// through [`HirType::addressed`]; only the declared types are read from a table.
    ///
    /// An id the table does not reach may name anything, which costs a leak.
    pub fn names_no_storage(&self, ty: &HirType) -> bool {
        ty.addressed(&mut |id| self.addressed_by(id)) == Addressed::Nothing
    }

    /// What a value of the declared type `id` can address, as wide as can be for one
    /// that is not plain data.
    fn addressed_by(&self, id: TypeId) -> Addressed {
        match self.plain_value_types.get(id.index()) {
            Some(true) => Addressed::Nothing,
            Some(false) | None => Addressed::Object,
        }
    }

    /// Whether `ty` is a value type that owns no resource, transitively
    /// ([`axle_hir::program::HirProgram::is_inert_value_type`]).
    pub fn is_inert_value(&self, ty: &HirType) -> bool {
        matches!(ty, HirType::User(id) if self.names_inert_value_type(*id))
    }

    /// Whether a copy of a value of type `ty` names no storage anyone releases:
    /// a number, an enum without a payload, a struct of plain data. The lowest
    /// rung of `Keep::of_stored_type`, asked for the reader that must tell
    /// such a value from a struct holding a buffer, which the type alone spells
    /// the same way.
    pub fn store_holds_nothing(&self, ty: &HirType) -> bool {
        Keep::of_stored_type(ty, self) == Keep::Nothing
    }
}

/// The captured half of [`Keep::of_stored_type`]: the type definitions, by
/// `TypeId`. An id the table does not reach reads as a value type owning
/// something, landing on `Retained`, never `Sole`: a `Sole` invented for an unproven
/// id would reject a valid program.
impl StoredTypes for OwnershipFacts {
    fn names_value_type(&self, id: TypeId) -> bool {
        self.value_types.get(id.index()).copied().unwrap_or(true)
    }

    fn names_inert_value_type(&self, id: TypeId) -> bool {
        self.inert_value_types
            .get(id.index())
            .copied()
            .unwrap_or(false)
    }
}
