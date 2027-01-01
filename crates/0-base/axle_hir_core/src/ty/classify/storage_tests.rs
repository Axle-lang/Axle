//! Tests for `HirType::is_laid_out_in_its_holder`: a value struct, an enum or a
//! static array lies in the place that holds it; a pointer or a buffer does not.

use crate::ids::TypeId;
use crate::ty::{ArraySize, HirType};

const ELEMENTS: u64 = 4;
const OWNER: TypeId = TypeId::new(1);

fn static_array_of(elem: HirType) -> HirType {
    HirType::Array {
        elem: Box::new(elem),
        size: ArraySize::Static(ELEMENTS),
    }
}

fn dynamic_array_of(elem: HirType) -> HirType {
    HirType::Array {
        elem: Box::new(elem),
        size: ArraySize::Dynamic,
    }
}

#[test]
fn test_is_laid_out_in_its_holder_a_value_type_is_laid_out_in_its_holder() {
    assert!(HirType::User(OWNER).is_laid_out_in_its_holder());
}

#[test]
fn test_is_laid_out_in_its_holder_a_static_array_is_laid_out_in_its_holder() {
    assert!(static_array_of(HirType::I32).is_laid_out_in_its_holder());
}

/// Only the outer array decides: a static array of static arrays is laid out too.
#[test]
fn test_is_laid_out_in_its_holder_a_static_array_of_static_arrays_is_laid_out() {
    let grid = static_array_of(static_array_of(HirType::F64));
    assert!(grid.is_laid_out_in_its_holder());
}

/// A dynamic array keeps its elements behind a pointer, so it is not laid out.
#[test]
fn test_is_laid_out_in_its_holder_a_dynamic_array_is_not_laid_out() {
    assert!(!dynamic_array_of(HirType::I32).is_laid_out_in_its_holder());
}

#[test]
fn test_is_laid_out_in_its_holder_a_static_array_of_dynamic_arrays_is_laid_out() {
    let rows = static_array_of(dynamic_array_of(HirType::I32));
    assert!(rows.is_laid_out_in_its_holder());
}

/// A class object is reached through its owning pointer, not stored in the holder.
#[test]
fn test_is_laid_out_in_its_holder_a_class_behind_an_owning_pointer_is_not_laid_out() {
    let object = HirType::HeapOwned(Box::new(HirType::User(OWNER)));
    assert!(!object.is_laid_out_in_its_holder());
}

#[test]
fn test_is_laid_out_in_its_holder_a_shared_handle_is_not_laid_out() {
    let shared = HirType::HeapShared(Box::new(HirType::User(OWNER)));
    assert!(!shared.is_laid_out_in_its_holder());
}

/// The nullable wrapper is not the array it wraps: the check asks the type as written.
#[test]
fn test_is_laid_out_in_its_holder_a_nullable_static_array_is_not_laid_out() {
    let nullable = HirType::Nullable(Box::new(static_array_of(HirType::I32)));
    assert!(!nullable.is_laid_out_in_its_holder());
}

#[test]
fn test_is_laid_out_in_its_holder_scalars_and_strings_are_not_laid_out() {
    for ty in [HirType::I32, HirType::F64, HirType::Bool, HirType::String] {
        assert!(!ty.is_laid_out_in_its_holder(), "{ty:?}");
    }
}
