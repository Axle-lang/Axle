//! Invariants of a type's layout and of the runtime tag that names it.
//!
//! Two tables decide what an object *is* at run time: the field permutation
//! `hir_analyses::field_layout` records, and the `__type_id` tag a class's
//! qualified name derives to. Both are read at every access — so a table that
//! is wrong is wrong everywhere and reported nowhere, which is why a
//! non-permutation and a tag collision are refused here rather than tolerated.
//!
//! The stdlib handle classes sit alongside them: they are synthesised, not
//! written, so their shape is the synthesiser's contract rather than a user's
//! declaration.

use std::fmt::Debug;

/// `hir_analyses::field_layout` recorded a field permutation that is not one:
/// two fields claim the same slot, or a slot is out of range. Every field
/// access is addressed through that table, so the layout it describes would be
/// wrong everywhere and reported nowhere.
pub fn field_slots_not_a_permutation(id: axle_hir_core::ids::TypeId) -> String {
    format!(
        "field_layout produced a non-permutation for TypeId({}): two fields share a slot",
        id.0
    )
}

/// A write to a field `hir_analyses::field_inline` folded into its parent gave
/// it something other than a fresh allocation. The gate that chose the field
/// admits it only when *every* write is one, because a value from anywhere else
/// is a value somebody may still hold — so the sub-object has nowhere to be
/// built from, and building it anyway would move an object out from under its
/// owner.
pub fn inlined_field_write_is_not_fresh(id: axle_hir_core::ids::TypeId) -> String {
    format!(
        "an inlined field of TypeId({}) was assigned a value that is not a fresh allocation",
        id.0
    )
}

/// A release statement reached codegen naming a field `hir_analyses::field_inline`
/// folded into its parent. The sub-object has no allocation of its own, so the
/// fold deletes every such release; lowering one would hand the allocator an
/// interior pointer.
pub fn release_of_inlined_field(id: axle_hir_core::ids::TypeId) -> String {
    format!(
        "a release statement names an inlined field of class TypeId({}); field_inline deletes those",
        id.0
    )
}

/// A `RefcountDec` reached codegen over a parameter stamped `Borrows`: the
/// parameter received no co-ownership increment, so the decrement would take a
/// count its caller still holds.
pub fn refcount_dec_of_borrowed_parameter(id: axle_hir_core::ids::ParamId) -> String {
    format!(
        "a refcount decrement names parameter ParamId({}) stamped Borrows; sema emits none",
        id.0
    )
}

/// Stdlib-handle-class lookup returned a non-class `HirTypeDef`.
pub fn stdlib_handle_not_class(id: axle_hir_core::ids::TypeId) -> String {
    format!("stdlib handle TypeId({}) is not a class", id.0)
}

/// Stdlib handle class's method list is missing the synthetic
/// `_new` ctor that `register::register_synthetic_ctor`
/// should have appended.
pub fn stdlib_class_no_new_ctor(class_name: &str) -> String {
    format!(
        "stdlib class `{}` has no `_new` ctor registered on its method list",
        class_name
    )
}

pub const IS_CHECK_NON_CLASS_TYPEDEF: &str =
    "is-check receiver type id resolves to a non-class HirTypeDef";

/// `is-check receiver isn't a class type: <ty>` — sema accepted a
/// non-class scrutinee for `x is T`. Should be caught by
/// `type_ops::type_check` before reaching codegen.
pub fn is_check_receiver_not_class(ty: impl Debug) -> String {
    format!("is-check receiver isn't a class type: {:?}", ty)
}

/// A type whose layout reserves a `__type_id` slot, but whose definition
/// carries no recoverable name. The tag is derived from the qualified name, so
/// a nameless type observed through its tag is a drift between the layout that
/// reserved the slot and the definition behind it — and a stamp that guessed a
/// value would put an object in a class no reader names.
pub fn rtti_tag_type_has_no_name(ty: axle_hir_core::ids::TypeId) -> String {
    format!("RTTI tag requested for type id {} which has no name", ty.0)
}

/// Two classes whose qualified names derive to one runtime tag. Refused rather
/// than tolerated: an `is` check would answer true for the wrong class, and a
/// trait `switch` would enter one class's case holding an instance of the
/// other, calling a method against a layout that is not its own.
pub fn rtti_tag_collision(first: &str, second: &str, tag: u32) -> String {
    format!(
        "runtime type tags collide: `{first}` and `{second}` both derive to {tag}; \
         rename one of them"
    )
}
