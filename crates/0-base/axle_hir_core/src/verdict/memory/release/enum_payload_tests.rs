//! Tests for the enum payload verdicts: which payload field types an enum owns, which
//! of them it takes over from the operand it is built from, and what a dynamic array
//! payload asks of its element.

use super::*;
use crate::ids::TypeId;
use crate::ty::{ArraySize, HirType};

const CLASS: TypeId = TypeId::new(4);
const ELEMENTS: u64 = 2;

fn static_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(ELEMENTS),
    }
}

fn dynamic_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

fn class_owned() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(CLASS)))
}

#[test]
fn test_enum_payload_is_taken_over_a_string_is_taken_over() {
    assert!(HirType::String.enum_payload_is_taken_over());
}

/// The constructor of a shared handle takes a reference of its own, so the operand
/// keeps its owner.
#[test]
fn test_enum_payload_is_taken_over_a_shared_handle_is_not_taken_over() {
    let shared = HirType::HeapShared(Box::new(HirType::User(CLASS)));
    assert!(!shared.enum_payload_is_taken_over());
}

#[test]
fn test_enum_payload_is_taken_over_an_owned_class_object_is_taken_over() {
    assert!(class_owned().enum_payload_is_taken_over());
}

/// A boxed value that is not a class is not a payload the language lets be written.
#[test]
fn test_enum_payload_release_a_boxed_scalar_owns_nothing() {
    let boxed = HirType::HeapOwned(Box::new(HirType::I32));
    assert!(boxed
        .enum_payload_release(|_| ArrayElementCleanup::None)
        .is_none());
    assert!(!boxed.enum_payload_owns_resource());
}

#[test]
fn test_enum_payload_release_an_owned_class_object_releases_that_class() {
    let shape = class_owned().enum_payload_release(|_| ArrayElementCleanup::None);
    assert!(matches!(shape, Some(ReleaseShape::Object(Some(id))) if id == CLASS));
}

/// A static array is laid out in the payload, with no buffer of its own to free.
#[test]
fn test_enum_payload_release_a_static_array_owns_nothing() {
    assert!(static_array()
        .enum_payload_release(|_| ArrayElementCleanup::None)
        .is_none());
    assert!(!static_array().enum_payload_owns_resource());
}

#[test]
fn test_enum_payload_release_a_dynamic_array_asks_its_element_type_for_the_slots() {
    let mut asked = Vec::new();
    let shape = dynamic_array().enum_payload_release(|element| {
        asked.push(element.clone());
        ArrayElementCleanup::FreeString
    });
    assert_eq!(asked, vec![HirType::I32]);
    assert!(matches!(
        shape,
        Some(ReleaseShape::Array(ArrayElementCleanup::FreeString))
    ));
}

#[test]
fn test_enum_payload_release_a_static_array_never_asks_for_slots() {
    let mut asked = 0;
    let _ = static_array().enum_payload_release(|_| {
        asked += 1;
        ArrayElementCleanup::None
    });
    assert_eq!(asked, 0);
}

#[test]
fn test_enum_payload_owns_resource_a_dynamic_array_owns_its_buffer() {
    assert!(dynamic_array().enum_payload_owns_resource());
}

#[test]
fn test_enum_payload_owns_resource_a_plain_scalar_owns_nothing() {
    assert!(!HirType::I32.enum_payload_owns_resource());
}
