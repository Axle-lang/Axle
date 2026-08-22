use axle_ast::*;

// ============ TYPE VARIANTS ============

#[test]
fn test_type_primitives() {
    assert_eq!(AxleType::Void, AxleType::Void);
    assert_eq!(AxleType::Boolean, AxleType::Boolean);
    assert_eq!(AxleType::I32, AxleType::I32);
    assert_eq!(AxleType::F64, AxleType::F64);
    assert_eq!(AxleType::String, AxleType::String);
    assert_eq!(AxleType::Char, AxleType::Char);
}

#[test]
fn test_type_array() {
    let array_type = AxleType::Array {
        element_type: Box::new(AxleType::I32),
        size: Some(10),
    };

    assert!(matches!(array_type, AxleType::Array { .. }));
}

#[test]
fn test_type_pointer() {
    let ptr_type = AxleType::Pointer(Some(Box::new(AxleType::I32)));
    assert!(matches!(ptr_type, AxleType::Pointer(_)));
}

#[test]
fn test_type_nullable() {
    let nullable = AxleType::Nullable(Box::new(AxleType::String));
    assert!(matches!(nullable, AxleType::Nullable(_)));
}

#[test]
fn test_type_named() {
    let named = AxleType::Named {
        name: "Point".to_string(),
        generic_args: vec![],
        is_dyn: false,
    };

    assert!(matches!(named, AxleType::Named { .. }));
}

#[test]
fn test_type_function() {
    let func_type = AxleType::Function {
        params: vec![AxleType::I32, AxleType::I32],
        return_type: Box::new(AxleType::I32),
        is_async: false,
        is_variadic: false,
        abi: None,
    };

    assert!(matches!(func_type, AxleType::Function { .. }));
}
