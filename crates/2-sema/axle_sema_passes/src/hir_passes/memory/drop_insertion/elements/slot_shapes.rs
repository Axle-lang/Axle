//! Which declared array types hold slots that owe per-slot work.
//!
//! Entry: a binding's declared type and the program's type facts. Exit: one
//! answer per slot shape — a teardown to dispatch, a count to balance, a heap
//! object or an inner buffer to free, a struct laid out in a frame array.
//!
//! Each reads the type alone: who may release the slots is
//! [`super::elem_ownership`]'s question.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::program::HirTypeDef;

/// What `T[]` bindings an element-ownership proof is asked about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum AskedOf {
    /// The arrays whose slots owe a per-slot release — the question a cleanup
    /// asks, and the only arrays it has anything to emit for.
    TeardownArrays,
    /// Every array of class objects. A producer verdict is about what its
    /// result can *name*, not about what a teardown would free: a result built
    /// over fresh objects names no operand's storage whether or not the element
    /// class has a destructor.
    ObjectArrays,
}

/// The program's type tables, asked what the slots of a declared array hold.
#[derive(Clone, Copy)]
pub(in super::super) struct SlotTables<'a> {
    /// The classes and structs that carry a destructor.
    pub(in super::super) destructors: &'a HashSet<TypeId>,
    /// Every type that names a trait: such an element owes a teardown too,
    /// dispatched on the slot's runtime tag.
    pub(in super::super) traits: &'a HashSet<TypeId>,
    /// The program's type table, to tell a heap class from a value type.
    pub(in super::super) types: &'a [(TypeId, HirTypeDef)],
    /// Every stdlib class whose value is a registry index rather than an
    /// address ([`axle_hir::program::HirProgram::stdlib_handle_classes`]): a slot
    /// of one is not a heap object and must not be freed.
    pub(in super::super) handle_classes: &'a HashSet<TypeId>,
}

impl SlotTables<'_> {
    /// Whether a proof about `asked_of` answers for a binding declared `ty`.
    pub(in super::super) fn covers(&self, asked_of: AskedOf, ty: &HirType) -> bool {
        // A `T[][]`'s slots are allocations as an object's are, and a producer
        // returning one hands its inner buffers over with it.
        let holds_objects =
            self.owes_teardown(ty) || self.holds_heap_class(ty) || holds_owned_buffers(ty);
        match asked_of {
            AskedOf::ObjectArrays => holds_objects,
            AskedOf::TeardownArrays => {
                holds_objects
                    || has_refcount_slot(ty)
                    || InlineValueElements::of(ty, self.destructors, self.types).is_some()
            }
        }
    }

    /// Whether a dynamic `T[]` of this declared type owes a per-slot teardown.
    ///
    /// Three element shapes answer yes: a class with a destructor (the walk runs
    /// it, then frees the object), a trait (the walk dispatches on the slot's
    /// `__type_id` and runs the concrete class's teardown), and a struct whose
    /// fields hold storage (the walk runs its destructor on the slot itself).
    fn owes_teardown(&self, ty: &HirType) -> bool {
        released_slot_class(ty)
            .is_some_and(|class| self.destructors.contains(&class) || self.traits.contains(&class))
    }

    /// Whether a dynamic `T[]` of this declared type holds heap-class objects the
    /// array would own: [`Self::owes_teardown`] without the destructor, since a
    /// `new`'d object owes its slot a free all the same. A struct or enum element
    /// is stored inline and is not one, and a stdlib handle holds a registry index
    /// rather than an address.
    fn holds_heap_class(&self, ty: &HirType) -> bool {
        released_slot_class(ty).is_some_and(|class| {
            axle_hir::program::is_heap_class(self.types, self.handle_classes, class)
        })
    }
}

/// The struct elements of a `T[N]` laid out in the frame, each owing a
/// teardown of the storage its fields hold.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) struct InlineValueElements {
    pub(in super::super) struct_id: TypeId,
    pub(in super::super) count: u64,
}

impl InlineValueElements {
    /// `Some` when `ty` is a static array of a struct with a destructor.
    pub(in super::super) fn of(
        ty: &HirType,
        has_dtor: &HashSet<TypeId>,
        types: &[(TypeId, HirTypeDef)],
    ) -> Option<Self> {
        let HirType::Array {
            size: ArraySize::Static(count),
            elem,
        } = ty
        else {
            return None;
        };
        let HirType::User(struct_id) = elem.as_ref() else {
            return None;
        };
        (has_dtor.contains(struct_id) && axle_hir::program::is_struct_value(types, *struct_id))
            .then_some(Self {
                struct_id: *struct_id,
                count: *count,
            })
    }
}

/// The element a dynamic `T[]` of this declared type holds.
///
/// [`HirType::peel_pointer`] covers the `HeapOwned<elem>` spelling a buffer
/// local takes once the allocation has been routed, which is the same peel
/// `emit_dec` applies before it classifies.
fn dynamic_slot_element(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => Some(elem.as_ref()),
        other => other.peel_pointer(),
    }
}

/// The type a slot's release is chosen by, unless the slots are `Shared<U>` /
/// `Weak<U>`: those are refcount arithmetic, not releases, and `classify` routes
/// them before it ever asks about ownership.
fn released_slot_class(ty: &HirType) -> Option<TypeId> {
    dynamic_slot_element(ty)
        .filter(|elem| !matches!(elem, HirType::HeapShared(_) | HirType::HeapWeak(_)))
        .and_then(HirType::peel_class_id)
}

/// Whether a dynamic `T[]` of this declared type holds slots that owe a
/// refcount release — the `Shared<U>` / `Weak<U>` arrays.
///
/// They are not object owners ([`SlotTables::owes_teardown`] excludes them: a
/// decrement balances a count, it does not free storage), but they are still
/// **owned slots**: overwriting one must decrement what it held. The reclaim
/// proof is asked about them for that reason, and the same store-never-read
/// walk answers it.
fn has_refcount_slot(ty: &HirType) -> bool {
    dynamic_slot_element(ty)
        .is_some_and(|elem| matches!(elem, HirType::HeapShared(_) | HirType::HeapWeak(_)))
}

/// Whether a dynamic `T[]` of this declared type holds buffers of its own — a
/// `T[][]`, whose every live slot is a header-prefixed allocation the walk
/// frees when the array is proven the one route to it.
fn holds_owned_buffers(ty: &HirType) -> bool {
    dynamic_slot_element(ty).is_some_and(HirType::is_dynamic_array)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::with_program_tables;
    use crate::tests;

    /// One parameter per slot shape, named for what its slots hold.
    const SHAPES: &str = "trait Shape { fn area(self) : i32; }
class Square : Shape {
    pub side : i32;
    Square(side : i32) { self.side = side; }
    pub fn area(self) : i32 { return self.side; }
}
class Tracked {
    pub v : i32;
    Tracked(v : i32) { self.v = v; }
    drop() { self.v = 0; }
}
fn shapes(
    tracked : Tracked[],
    plain : Square[],
    behind_trait : Shape[],
    counted : Shared<Square>[],
    buffers : i32[][],
    scalars : i32[]
) : i32 { return 0; }
fn main() : i32 { return 0; }
";

    /// The parameters of `shapes` a proof about `asked_of` answers for.
    fn covered(asked_of: AskedOf) -> Vec<String> {
        let program = tests::analyze_code_uninlined(SHAPES);
        with_program_tables(&program, |tables| {
            tests::user_fn(&program, "shapes")
                .params
                .iter()
                .filter(|p| tables.slots().covers(asked_of, &p.ty))
                .map(|p| p.name.clone())
                .collect()
        })
    }

    #[test]
    fn test_slot_tables_object_arrays_cover_every_slot_that_is_an_allocation() {
        assert_eq!(
            covered(AskedOf::ObjectArrays),
            ["tracked", "plain", "behind_trait", "buffers"]
        );
    }

    /// A count is given back without freeing storage, so only a teardown asks
    /// about it.
    #[test]
    fn test_slot_tables_teardown_arrays_add_the_counted_slots() {
        assert_eq!(
            covered(AskedOf::TeardownArrays),
            ["tracked", "plain", "behind_trait", "counted", "buffers"]
        );
    }
}
