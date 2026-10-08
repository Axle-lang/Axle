use axle_ast::*;

// ============================================================================
// AxleType Tests
// ============================================================================

#[test]
fn test_type_void() {
    let ty = AxleType::Void;
    assert!(ty.is_void());
    assert!(!ty.is_integer());
}

#[test]
fn test_type_i32() {
    let ty = AxleType::I32;
    assert!(ty.is_integer());
    assert!(!ty.is_void());
}

#[test]
fn test_type_bool() {
    let ty = AxleType::Boolean;
    assert!(!ty.is_void());
    assert!(!ty.is_integer());
}

#[test]
fn test_type_pointer() {
    let inner = Box::new(AxleType::I32);
    let ty = AxleType::Pointer(Some(inner));
    assert!(matches!(ty, AxleType::Pointer(_)));
}

#[test]
fn test_type_array() {
    let element_type = Box::new(AxleType::String);
    let ty = AxleType::Array {
        element_type,
        size: Some(10),
    };
    assert!(matches!(ty, AxleType::Array { .. }));
}

#[test]
fn test_type_nullable() {
    let inner = Box::new(AxleType::String);
    let ty = AxleType::Nullable(inner);
    assert!(matches!(ty, AxleType::Nullable(inner) if matches!(inner.as_ref(), AxleType::String)));
}

#[test]
fn test_type_tuple() {
    let ty = AxleType::Tuple(vec![AxleType::I32, AxleType::Boolean], vec![None, None]);
    assert!(matches!(ty, AxleType::Tuple(ref v, _) if v.len() == 2));
}

#[test]
fn test_type_named() {
    let ty = AxleType::Named {
        name: "MyType".to_string(),
        generic_args: vec![],
        is_dyn: false,
    };
    assert!(matches!(ty, AxleType::Named { .. }));
}

#[test]
fn test_type_future() {
    let inner = Box::new(AxleType::I32);
    let ty = AxleType::Future(inner);
    assert!(matches!(ty, AxleType::Future(_)));
}

#[test]
fn test_type_function() {
    let ty = AxleType::Function {
        params: vec![AxleType::I32, AxleType::Boolean],
        return_type: Box::new(AxleType::String),
        is_async: false,
        is_variadic: false,
        abi: None,
    };
    assert!(matches!(ty, AxleType::Function { .. }));
}

#[test]
fn test_type_inferred() {
    let ty = AxleType::Inferred;
    assert!(matches!(ty, AxleType::Inferred));
}

// ============================================================================
