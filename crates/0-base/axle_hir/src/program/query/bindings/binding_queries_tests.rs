//! Tests for the parameter queries of `binding_queries.rs`: which slots arrive holding
//! an address, so that a bare read of the parameter loads through it.

use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::ParamPassing;

use crate::program::HirParameter;

const FOUR: u64 = 4;

fn parameter(ty: HirType, passing: ParamPassing) -> HirParameter {
    HirParameter {
        id: ParamId::new(0),
        name: "value".to_string(),
        ty,
        passing,
        ..Default::default()
    }
}

fn static_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(FOUR),
    }
}

fn dynamic_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

#[test]
fn test_arrives_as_an_address_a_by_address_struct_arrives_as_an_address() {
    let user = HirType::User(TypeId::new(1));
    assert!(parameter(user, ParamPassing::ByAddress).arrives_as_an_address());
}

#[test]
fn test_arrives_as_an_address_a_read_only_address_arrives_as_an_address() {
    let user = HirType::User(TypeId::new(1));
    assert!(parameter(user, ParamPassing::ByReadOnlyAddress).arrives_as_an_address());
}

#[test]
fn test_arrives_as_an_address_a_struct_by_value_does_not_arrive_as_an_address() {
    let user = HirType::User(TypeId::new(1));
    assert!(!parameter(user, ParamPassing::ByValue).arrives_as_an_address());
}

#[test]
fn test_arrives_as_an_address_a_static_array_by_value_arrives_as_an_address() {
    assert!(parameter(static_array(), ParamPassing::ByValue).arrives_as_an_address());
}

#[test]
fn test_arrives_as_an_address_a_dynamic_array_by_value_does_not_arrive_as_an_address() {
    assert!(!parameter(dynamic_array(), ParamPassing::ByValue).arrives_as_an_address());
}

#[test]
fn test_arrives_as_an_address_a_nullable_static_array_arrives_as_an_address() {
    let nullable = HirType::Nullable(Box::new(static_array()));
    assert!(parameter(nullable, ParamPassing::ByValue).arrives_as_an_address());
}

#[test]
fn test_arrives_as_an_address_a_plain_scalar_by_value_does_not_arrive_as_an_address() {
    assert!(!parameter(HirType::I32, ParamPassing::ByValue).arrives_as_an_address());
}
