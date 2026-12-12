//! Display prefixes, constructor mapping and the `IrError` conversion of
//! [`CodegenError`].

use axle_hir_core::ids::{MethodId, TypeId};

use axle_codegen_llvm_kernel::ir::IrError;
use axle_link::LinkError;

use super::*;

/// Each constructor maps to its enum variant and the `thiserror`
/// `Display` carries the documented stable prefix — the wording
/// the CLI / LSP print verbatim.
#[test]
fn test_constructors_carry_their_stable_display_prefix() {
    assert!(matches!(llvm_err("x"), CodegenError::LlvmError { .. }));
    assert_eq!(llvm_err("x").to_string(), "LLVM error: x");

    assert!(matches!(emit_err("x"), CodegenError::EmitError { .. }));
    assert_eq!(emit_err("x").to_string(), "Emit error: x");

    assert!(matches!(internal_err("x"), CodegenError::Internal { .. }));
    assert_eq!(internal_err("x").to_string(), "Internal codegen error: x");

    assert!(matches!(unsupported("x"), CodegenError::Unsupported { .. }));
    assert_eq!(unsupported("x").to_string(), "Unsupported feature: x");
}

/// The driver-boundary wrapper yields exactly one error carrying
/// the same message as the scalar constructor.
#[test]
fn test_llvm_err_vec_wraps_single_message() {
    let v = llvm_err_vec("boom");
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].to_string(), "LLVM error: boom");
}

/// An id-parametrised factory weaves the newtype's `.0` into the
/// message — locking the rendering against silent drift.
#[test]
fn test_struct_layout_missing_renders_typeid() {
    let m = msg::struct_layout_missing(TypeId::new(7));
    assert!(m.contains("TypeId(7)"), "got: {m}");
}

/// `method_out_of_range(method, class)` must keep the two ids in
/// the documented order — an argument inversion would swap them
/// in the text without a type error (anti-inversion guard).
#[test]
fn test_method_out_of_range_keeps_id_order() {
    let m = msg::method_out_of_range(MethodId::new(2), TypeId::new(5));
    let method_pos = m.find("MethodId(2)").expect("method id present");
    let class_pos = m.find("TypeId(5)").expect("class id present");
    assert!(
        method_pos < class_pos,
        "MethodId must precede TypeId in the message; got: {m}"
    );
}

/// The error case: a `BuilderError` converts into the `LlvmError`
/// variant.
#[test]
fn test_from_builder_error_produces_llvm_error_variant() {
    let e: CodegenError = IrError::Builder("the builder is not positioned".into()).into();
    assert!(matches!(e, CodegenError::LlvmError { .. }));
}

/// Codegen errors name no source place: `span` and `hint` answer `None` for
/// every variant, which is what the two printers rely on to fall back to a
/// header-only report. A variant that started answering `Some` would be
/// read as a located error whose location the codegen never had.
#[test]
fn test_span_and_hint_are_absent_for_every_variant() {
    let variants = [
        CodegenError::LlvmError {
            message: "m".to_string(),
        },
        CodegenError::EmitError {
            message: "m".to_string(),
        },
        CodegenError::Unsupported {
            feature: "f".to_string(),
        },
        CodegenError::Internal {
            message: "m".to_string(),
        },
        CodegenError::Link(LinkError::Failed {
            message: "m".to_string(),
        }),
    ];
    for variant in &variants {
        assert!(variant.span().is_none(), "{variant}");
        assert!(variant.hint().is_none(), "{variant}");
    }
}

/// A structural IR violation with no datum becomes the internal error whose
/// text is the invariant alone: a sema↔codegen drift, not an LLVM refusal.
#[test]
fn test_ir_shape_violation_without_detail_becomes_internal_error() {
    let e: CodegenError = IrError::Shape {
        invariant: "phi arity",
        detail: None,
    }
    .into();
    assert!(matches!(e, CodegenError::Internal { .. }));
    assert_eq!(
        e.to_string(),
        "Internal codegen error: IR-assembly invariant violated: phi arity \
         — sema↔codegen contract breach"
    );
}

/// The datum the kernel held at the refusal is parenthesised after the
/// invariant; dropping it would leave the reader with the category and no
/// symbol or slot to look for.
#[test]
fn test_ir_shape_violation_with_detail_carries_the_detail() {
    let e: CodegenError = IrError::Shape {
        invariant: "phi arity",
        detail: Some("symbol foo".to_string()),
    }
    .into();
    let text = e.to_string();
    assert!(matches!(e, CodegenError::Internal { .. }));
    assert!(text.contains("phi arity (symbol foo)"), "got: {text}");
}

/// A call the kernel refused before any IR existed is a compiler fault, but
/// its message must carry the argument the caller passed: the fix lives at
/// the call site, and only the value names it.
#[test]
fn test_illegal_argument_becomes_internal_error_carrying_what_and_got() {
    let e: CodegenError = IrError::illegal_argument("gep index", "-1").into();
    let text = e.to_string();
    assert!(matches!(e, CodegenError::Internal { .. }));
    assert!(text.contains("gep index (-1)"), "got: {text}");
}
