//! Unit tests for `AxleType` → `HirType` resolution.

use axle_hir::{ArraySize, TypeId};

use super::*;

fn ctx() -> LowerCtx {
    LowerCtx::new()
}

fn sp() -> Span {
    Span::dummy()
}

#[test]
fn primitives_map_one_to_one() {
    let mut c = ctx();
    assert_eq!(resolve_type(&mut c, &AxleType::I8, sp()), HirType::I8);
    assert_eq!(resolve_type(&mut c, &AxleType::I16, sp()), HirType::I16);
    assert_eq!(resolve_type(&mut c, &AxleType::I32, sp()), HirType::I32);
    assert_eq!(resolve_type(&mut c, &AxleType::I64, sp()), HirType::I64);
    assert_eq!(resolve_type(&mut c, &AxleType::F32, sp()), HirType::F32);
    assert_eq!(resolve_type(&mut c, &AxleType::F64, sp()), HirType::F64);
    assert_eq!(
        resolve_type(&mut c, &AxleType::Boolean, sp()),
        HirType::Bool
    );
    assert_eq!(resolve_type(&mut c, &AxleType::Char, sp()), HirType::Char);
    assert_eq!(
        resolve_type(&mut c, &AxleType::String, sp()),
        HirType::String
    );
    assert_eq!(resolve_type(&mut c, &AxleType::Void, sp()), HirType::Unit);
    assert!(c.errors.is_empty());
}

#[test]
fn pointer_becomes_raw_ptr() {
    // `AxleType::Pointer` maps to `HirType::Ptr` (raw libc-style
    // pointer). Both `ptr` (opaque) and `ptr<T>` (typed) lower to
    // opaque LLVM `ptr` in codegen ; sema-side typing only.
    let mut c = ctx();
    let typed = resolve_type(
        &mut c,
        &AxleType::Pointer(Some(Box::new(AxleType::I32))),
        sp(),
    );
    assert_eq!(typed, HirType::Ptr(Some(Box::new(HirType::I32))));
    let opaque = resolve_type(&mut c, &AxleType::Pointer(None), sp());
    assert_eq!(opaque, HirType::Ptr(None));
}

#[test]
fn array_static_and_dynamic() {
    let mut c = ctx();
    let r = resolve_type(
        &mut c,
        &AxleType::Array {
            element_type: Box::new(AxleType::I64),
            size: Some(10),
        },
        sp(),
    );
    assert_eq!(
        r,
        HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Static(10),
        }
    );

    let r = resolve_type(
        &mut c,
        &AxleType::Array {
            element_type: Box::new(AxleType::Boolean),
            size: None,
        },
        sp(),
    );
    assert_eq!(
        r,
        HirType::Array {
            elem: Box::new(HirType::Bool),
            size: ArraySize::Dynamic,
        }
    );
}

/// An instance name the table does not hold is an internal fault, not the
/// user-facing "undefined type" on a type written correctly.
#[test]
fn test_named_instance_unregistered_name_reports_internal_error() {
    let mut c = ctx();
    let occurrence = named_instance(&mut c, "Model<i32>".to_string(), false, sp());
    assert!(matches!(occurrence, AxleType::Error));
    assert_eq!(c.errors.len(), 1);
    assert_eq!(c.errors[0].code, crate::ErrorCode::E0001);
    assert!(c.errors[0].message.contains("Model<i32>"));
}

#[test]
fn test_named_instance_registered_name_keeps_the_occurrence() {
    let mut c = ctx();
    c.naming
        .ids
        .bind_instance_name("Model<i32>".to_string(), TypeId::new(3));
    let occurrence = named_instance(&mut c, "Model<i32>".to_string(), false, sp());
    assert!(matches!(
        occurrence,
        AxleType::Named { ref name, .. } if name == "Model<i32>"
    ));
    assert!(c.errors.is_empty());
}

#[test]
fn nullable_range_future_recurse() {
    let mut c = ctx();
    let n = resolve_type(&mut c, &AxleType::Nullable(Box::new(AxleType::Char)), sp());
    assert_eq!(n, HirType::Nullable(Box::new(HirType::Char)));

    let r = resolve_type(&mut c, &AxleType::Range(Box::new(AxleType::I32)), sp());
    assert_eq!(r, HirType::Range(Box::new(HirType::I32)));

    let f = resolve_type(&mut c, &AxleType::Future(Box::new(AxleType::Boolean)), sp());
    assert_eq!(f, HirType::Future(Box::new(HirType::Bool)));
}

#[test]
fn tuple_recurses_elementwise() {
    let mut c = ctx();
    let t = resolve_type(
        &mut c,
        &AxleType::Tuple(
            vec![AxleType::I32, AxleType::String, AxleType::Boolean],
            vec![None, None, None],
        ),
        sp(),
    );
    assert_eq!(
        t,
        HirType::Tuple(vec![HirType::I32, HirType::String, HirType::Bool].into())
    );
}

#[test]
fn function_signature_preserves_flags() {
    let mut c = ctx();
    let f = resolve_type(
        &mut c,
        &AxleType::Function {
            params: vec![AxleType::I32, AxleType::String],
            return_type: Box::new(AxleType::Boolean),
            is_async: true,
            is_variadic: false,
            abi: None,
        },
        sp(),
    );
    match f {
        HirType::Function(sig) => {
            assert_eq!(sig.params, vec![HirType::I32, HirType::String]);
            assert_eq!(*sig.return_type, HirType::Bool);
            assert!(sig.is_async);
            assert!(!sig.is_variadic);
        }
        other => panic!("expected Function, got {:?}", other),
    }
}

#[test]
fn named_unknown_emits_e0014_and_returns_error() {
    // Unknown named types in user code must resolve to
    // `HirType::Error` so assignability's Unit-absorbs-anything
    // rule cannot mask secondary diagnostics.
    let mut c = ctx();
    let r = resolve_type(
        &mut c,
        &AxleType::Named {
            name: "Point".into(),
            generic_args: vec![],
            is_dyn: false,
        },
        sp(),
    );
    assert_eq!(r, HirType::Error, "unknown type must resolve to Error");
    assert!(
        !c.errors.is_empty(),
        "E0014 must have been emitted for unknown type"
    );
}

#[test]
fn named_known_resolves_from_table() {
    let mut c = ctx();
    c.naming.ids.insert_type("Point".into(), TypeId::new(7));
    let r = resolve_type(
        &mut c,
        &AxleType::Named {
            name: "Point".into(),
            generic_args: vec![],
            is_dyn: false,
        },
        sp(),
    );
    assert_eq!(r, HirType::User(TypeId::new(7)));
}

#[test]
fn named_class_resolves_to_heap_owned() {
    // Classes are reference types — `Counter` → `HeapOwned(User(id))`.
    let mut c = ctx();
    let id = TypeId::new(3);
    c.naming.ids.insert_type("Counter".into(), id);
    c.naming.sigs.class_type_ids.insert(id);
    let r = resolve_type(
        &mut c,
        &AxleType::Named {
            name: "Counter".into(),
            generic_args: vec![],
            is_dyn: false,
        },
        sp(),
    );
    assert_eq!(r, HirType::HeapOwned(Box::new(HirType::User(id))));
}

#[test]
fn named_struct_stays_user_type() {
    // Structs are value types — `Point` → `User(id)` (no HeapOwned wrapper).
    let mut c = ctx();
    let id = TypeId::new(4);
    c.naming.ids.insert_type("Point".into(), id);
    // NOT inserted into class_type_ids → treated as a value type.
    let r = resolve_type(
        &mut c,
        &AxleType::Named {
            name: "Point".into(),
            generic_args: vec![],
            is_dyn: false,
        },
        sp(),
    );
    assert_eq!(r, HirType::User(id));
}

#[test]
fn inferred_raises_error_and_returns_error_ty() {
    let mut c = ctx();
    let r = resolve_type(&mut c, &AxleType::Inferred, sp());
    assert_eq!(r, HirType::Error);
    assert_eq!(c.errors.len(), 1);
}

#[test]
fn error_type_passes_through_silently() {
    let mut c = ctx();
    let r = resolve_type(&mut c, &AxleType::Error, sp());
    assert_eq!(r, HirType::Error);
    assert!(c.errors.is_empty());
}

/// A stdlib source may name the throwable roots before their declarations are
/// visible across the stdlib / runtime crate boundary, so those fall back to
/// `Unit` and emit nothing.
#[test]
fn test_resolve_unknown_named_in_stdlib_mode_allows_the_exception_roots() {
    let mut c = ctx();
    c.opts.is_stdlib_module = true;
    let ty = resolve_type(
        &mut c,
        &AxleType::Named {
            name: "IOException".into(),
            generic_args: Vec::new(),
            is_dyn: false,
        },
        sp(),
    );
    assert_eq!(ty, HirType::Unit);
    assert!(c.errors.is_empty());
}

/// Every other unresolved name in a stdlib source is E0014 + `Error`, not a
/// silent `Unit`. An open fallback absorbs a typo: `fn read(b : ByteBuffr)`
/// would type its parameter `void`, assignability accepts `Unit` in both
/// directions at a call argument, and the Axle signature stops matching its
/// `#[axle_native]` shim — a divergence `axle_stdlib/build.rs` does not catch,
/// because it compares the mangled name and not the parameter shape.
#[test]
fn test_resolve_unknown_named_in_stdlib_mode_errors_outside_the_allowlist() {
    let mut c = ctx();
    c.opts.is_stdlib_module = true;
    let ty = resolve_type(
        &mut c,
        &AxleType::Named {
            name: "ByteBuffr".into(),
            generic_args: Vec::new(),
            is_dyn: false,
        },
        sp(),
    );
    assert_eq!(ty, HirType::Error);
    assert_eq!(c.errors.len(), 1, "expected exactly one E0014");
}
