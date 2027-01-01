//! Tests for `HirCallTarget::names_a_body` and `HirCallTarget::written_argument`:
//! which callees carry a body the compiler can read, and which one writes a caller's
//! buffer through an argument.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, ImportId, MethodId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape, BUFFER_ARGUMENT};

use crate::expr::{HirCallTarget, HirExpr};

const LANES: u32 = 8;

fn shape() -> VectorShape {
    VectorShape::new(VectorElem::F32, LANES)
}

fn vector(op: VectorOp) -> HirCallTarget {
    HirCallTarget::VectorBuiltin { shape: shape(), op }
}

fn indirect() -> HirCallTarget {
    HirCallTarget::Indirect(Box::new(HirExpr::error(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
    )))
}

fn trait_method() -> HirCallTarget {
    HirCallTarget::TraitMethod {
        trait_id: TypeId::new(1),
        method_index: TraitMethodIndex::new(0),
    }
}

#[test]
fn test_names_a_body_a_function_carries_a_body() {
    assert!(HirCallTarget::Function(FunctionId::new(2)).names_a_body());
}

#[test]
fn test_names_a_body_a_method_carries_a_body() {
    let method = HirCallTarget::Method {
        class: TypeId::new(1),
        method: MethodId::new(0),
    };
    assert!(method.names_a_body());
}

/// A dispatch picks its body at run time, and a builtin or an import has none in the
/// program: none of these names a body.
#[test]
fn test_names_a_body_a_dispatch_builtin_or_import_names_none() {
    let targets = [
        trait_method(),
        indirect(),
        HirCallTarget::Import(ImportId::new(0)),
        HirCallTarget::Constructor(TypeId::new(1)),
        vector(VectorOp::Store),
    ];
    for target in targets {
        assert!(!target.names_a_body(), "{target:?}");
    }
}

#[test]
fn test_written_argument_a_vector_store_writes_its_buffer_argument() {
    assert_eq!(
        vector(VectorOp::Store).written_argument(),
        Some(BUFFER_ARGUMENT)
    );
}

#[test]
fn test_written_argument_a_compressed_vector_store_writes_its_buffer_argument() {
    assert_eq!(
        vector(VectorOp::StoreCompressed).written_argument(),
        Some(BUFFER_ARGUMENT)
    );
}

/// Ops that only compute or read write no caller's buffer.
#[test]
fn test_written_argument_a_vector_op_that_reads_or_computes_writes_nothing() {
    for op in [
        VectorOp::Splat,
        VectorOp::Load,
        VectorOp::Sum,
        VectorOp::Fma,
    ] {
        assert_eq!(vector(op).written_argument(), None, "{op:?}");
    }
}

#[test]
fn test_written_argument_a_callee_with_a_body_writes_no_argument_through_the_call() {
    let targets = [
        HirCallTarget::Function(FunctionId::new(2)),
        HirCallTarget::Method {
            class: TypeId::new(1),
            method: MethodId::new(0),
        },
        trait_method(),
        HirCallTarget::Constructor(TypeId::new(1)),
        indirect(),
        HirCallTarget::Import(ImportId::new(0)),
    ];
    for target in targets {
        assert_eq!(target.written_argument(), None, "{target:?}");
    }
}
