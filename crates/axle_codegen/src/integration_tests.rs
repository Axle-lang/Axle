//! Comprehensive integration tests for LLVM code generation.
//!
//! These tests validate:
//! - Type mapping correctness
//! - Runtime function declarations
//! - Code generation orchestration
//! - Error handling

#[cfg(test)]
mod tests {
    use axle_common::Span;
    use axle_ast::types::AxleType;
    use axle_codegen::error::CodegenError;
    use axle_codegen::types::TypeMapper;

    // ============ TYPE MAPPING TESTS ============

    #[test]
    fn test_type_mapper_creation() {
        let context = inkwell::context::Context::create();
        let _mapper = TypeMapper::new(&context);
    }

    #[test]
    fn test_map_all_primitive_types() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let types = vec![
            AxleType::Byte,
            AxleType::Short,
            AxleType::Int,
            AxleType::Long,
            AxleType::Byte,
            AxleType::Short,
            AxleType::Int,
            AxleType::Long,
            AxleType::Float,
            AxleType::Double,
            AxleType::Boolean,
            AxleType::Char,
        ];

        for ty in types {
            assert!(mapper.map_type(&ty).is_ok(), "Failed to map type: {:?}", ty);
        }
    }

    #[test]
    fn test_integer_type_classification() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.is_integer_type(&AxleType::Byte));
        assert!(mapper.is_integer_type(&AxleType::Int));
        assert!(mapper.is_integer_type(&AxleType::Long));
        assert!(mapper.is_integer_type(&AxleType::Int));

        assert!(!mapper.is_integer_type(&AxleType::Float));
        assert!(!mapper.is_integer_type(&AxleType::Boolean));
    }

    #[test]
    fn test_float_type_classification() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.is_float_type(&AxleType::Float));
        assert!(mapper.is_float_type(&AxleType::Double));

        assert!(!mapper.is_float_type(&AxleType::Int));
        assert!(!mapper.is_float_type(&AxleType::Boolean));
    }

    #[test]
    fn test_pointer_type_mapping() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let ptr_i32 = AxleType::Pointer(Box::new(AxleType::Int));
        let ptr_f64 = AxleType::Pointer(Box::new(AxleType::Double));

        assert!(mapper.map_type(&ptr_i32).is_ok());
        assert!(mapper.map_type(&ptr_f64).is_ok());
        assert!(mapper.is_pointer_type(&ptr_i32));
    }

    #[test]
    fn test_string_type_mapping() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.map_type(&AxleType::StringType).is_ok());
    }

    #[test]
    fn test_nullable_pointer_type() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let nullable_ptr = AxleType::Nullable(Box::new(AxleType::Pointer(Box::new(AxleType::Int))));
        assert!(mapper.map_type(&nullable_ptr).is_ok());
    }

    #[test]
    fn test_nullable_value_type() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let nullable_int = AxleType::Nullable(Box::new(AxleType::Int));
        assert!(mapper.map_type(&nullable_int).is_ok());
    }

    #[test]
    fn test_array_type_mapping() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let array = AxleType::Array {
            element_type: Box::new(AxleType::Int),
            size: Some(10),
        };
        assert!(mapper.map_type(&array).is_ok());
    }

    #[test]
    fn test_unknown_named_type_error() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let unknown = AxleType::Named {
            name: "UnknownType".to_string(),
            generic_args: vec![],
        };
        assert!(mapper.map_type(&unknown).is_err());
    }

    #[test]
    fn test_void_type_error() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.map_type(&AxleType::Void).is_err());
    }

    #[test]
    fn test_inferred_type_error() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.map_type(&AxleType::Inferred).is_err());
    }

    // ============ SIZE OF TYPE TESTS ============

    #[test]
    fn test_size_of_integer_types() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        assert_eq!(mapper.size_of_type(&AxleType::Byte), 1);
        assert_eq!(mapper.size_of_type(&AxleType::Short), 2);
        assert_eq!(mapper.size_of_type(&AxleType::Int), 4);
        assert_eq!(mapper.size_of_type(&AxleType::Long), 8);
    }

    #[test]
    fn test_size_of_float_types() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        assert_eq!(mapper.size_of_type(&AxleType::Float), 4);
        assert_eq!(mapper.size_of_type(&AxleType::Double), 8);
    }

    #[test]
    fn test_size_of_pointer() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let ptr = AxleType::Pointer(Box::new(AxleType::Int));
        assert_eq!(mapper.size_of_type(&ptr), 8); // 64-bit system
    }

    #[test]
    fn test_size_of_string() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        assert_eq!(mapper.size_of_type(&AxleType::StringType), 16); // ptr + len
    }

    // ============ FUNCTION TYPE TESTS ============

    #[test]
    fn test_function_type_no_args_returns_i32() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let result = mapper.function_type(&AxleType::Int, &[]);
        assert!(result.is_ok());
    }

    #[test]
    fn test_function_type_with_args() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let result = mapper.function_type(&AxleType::Int, &[AxleType::Int, AxleType::Int]);
        assert!(result.is_ok());
    }

    #[test]
    fn test_function_type_void_return() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let result = mapper.function_type(&AxleType::Void, &[]);
        assert!(result.is_ok());
    }

    #[test]
    fn test_function_type_mixed_args() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let args = vec![AxleType::Int, AxleType::Double, AxleType::Boolean];
        let result = mapper.function_type(&AxleType::Int, &args);
        assert!(result.is_ok());
    }

    // ============ ERROR HANDLING TESTS ============

    #[test]
    fn test_codegen_error_unknown_type_message() {
        let err = CodegenError::UnknownType {
            type_name: "MyType".to_string(),
            span: Span::new(0, 1),
        };
        assert!(err.message().contains("MyType"));
    }

    #[test]
    fn test_codegen_error_undefined_variable_hint() {
        let err = CodegenError::UndefinedVariable {
            variable_name: "x".to_string(),
            span: Span::new(0, 1),
        };
        assert!(err.hint().is_some());
        assert!(err.hint().unwrap().contains("x"));
    }

    #[test]
    fn test_codegen_error_undefined_function_hint() {
        let err = CodegenError::UndefinedFunction {
            function_name: "foo".to_string(),
            span: Span::new(0, 1),
        };
        assert!(err.hint().is_some());
        assert!(err.hint().unwrap().contains("foo"));
    }

    #[test]
    fn test_codegen_error_span_preservation() {
        let span = Span::new(42, 100);
        let err = CodegenError::UndefinedVariable {
            variable_name: "x".to_string(),
            span,
        };
        assert_eq!(err.span(), Some(span));
    }

    #[test]
    fn test_codegen_error_internal_has_no_span() {
        let err = CodegenError::Internal {
            message: "Something went wrong".to_string(),
        };
        assert_eq!(err.span(), None);
    }

    // ============ RUNTIME FUNCTION DECLARATION TESTS ============

    #[test]
    fn test_runtime_functions_exist() {
        let context = inkwell::context::Context::create();
        let module = context.create_module("test");
        let funcs = axle_codegen::runtime::declare_runtime_functions(&context, &module);

        assert!(funcs.contains_key("malloc"));
        assert!(funcs.contains_key("free"));
        assert!(funcs.contains_key("memcpy"));
        assert!(funcs.contains_key("memset"));
        assert!(funcs.contains_key("axle_printf_0"));
        assert!(funcs.contains_key("axle_printf_s"));
        assert!(funcs.contains_key("axle_printf_d"));
        assert!(funcs.contains_key("axle_printf_f"));
        assert!(funcs.contains_key("exit"));
        assert!(funcs.contains_key("sleep"));
        assert!(funcs.contains_key("now"));
    }

    #[test]
    fn test_runtime_functions_count() {
        let context = inkwell::context::Context::create();
        let module = context.create_module("test");
        let funcs = axle_codegen::runtime::declare_runtime_functions(&context, &module);

        assert_eq!(funcs.len(), 11);
    }

    // ============ CODEGEN ORCHESTRATION TESTS ============

    #[test]
    fn test_codegen_creation() {
        let context = inkwell::context::Context::create();
        let _codegen = axle_codegen::Codegen::new(&context, "test");
    }

    #[test]
    fn test_codegen_functions_map_initialized() {
        let context = inkwell::context::Context::create();
        let codegen = axle_codegen::Codegen::new(&context, "test");

        assert!(codegen.functions.is_empty());
    }

    #[test]
    fn test_codegen_variables_map_initialized() {
        let context = inkwell::context::Context::create();
        let codegen = axle_codegen::Codegen::new(&context, "test");

        assert!(codegen.variables.is_empty());
    }

    #[test]
    fn test_codegen_runtime_functions_initialized() {
        let context = inkwell::context::Context::create();
        let codegen = axle_codegen::Codegen::new(&context, "test");

        assert!(!codegen.runtime_fns.is_empty());
        assert!(codegen.runtime_fns.contains_key("malloc"));
    }

    #[test]
    fn test_codegen_module_verification() {
        let context = inkwell::context::Context::create();
        let codegen = axle_codegen::Codegen::new(&context, "test");

        assert!(codegen.verify().is_ok());
    }

    // ============ EDGE CASE TESTS ============

    #[test]
    fn test_nested_pointer_types() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let ptr_ptr_i32 = AxleType::Pointer(Box::new(AxleType::Pointer(Box::new(AxleType::Int))));
        assert!(mapper.map_type(&ptr_ptr_i32).is_ok());
    }

    #[test]
    fn test_array_of_pointers() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let array_of_ptrs = AxleType::Array {
            element_type: Box::new(AxleType::Pointer(Box::new(AxleType::Int))),
            size: Some(5),
        };
        assert!(mapper.map_type(&array_of_ptrs).is_ok());
    }

    #[test]
    fn test_pointer_to_array() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let ptr_to_array = AxleType::Pointer(Box::new(AxleType::Array {
            element_type: Box::new(AxleType::Int),
            size: Some(10),
        }));
        assert!(mapper.map_type(&ptr_to_array).is_ok());
    }

    #[test]
    fn test_future_type_mapping() {
        let context = inkwell::context::Context::create();
        let mapper = TypeMapper::new(&context);

        let future_i32 = AxleType::Future(Box::new(AxleType::Int));
        assert!(mapper.map_type(&future_i32).is_ok());
    }
}
