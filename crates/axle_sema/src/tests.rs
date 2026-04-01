#[cfg(test)]
mod comprehensive_tests {
    use crate::{analyze, SemanticResult, TypedProgram};
    use axle_lexer::tokenize;
    use axle_parser::parse;

    fn analyze_code(source: &str) -> SemanticResult<TypedProgram> {
        let tokens = tokenize(source).map_err(|_| vec![])?;
        let program = parse(tokens).map_err(|_| vec![])?;
        analyze(&program)
    }

    // ============ TYPE INFERENCE TESTS ============

    #[test]
    fn test_type_inference_integer() {
        assert!(analyze_code("function main(): void { var x = 42; }").is_ok());
    }

    #[test]
    fn test_type_inference_float() {
        assert!(analyze_code("function main(): void { var x = 3.14; }").is_ok());
    }

    #[test]
    fn test_type_inference_string() {
        assert!(analyze_code("function main(): void { var x = \"hello\"; }").is_ok());
    }

    #[test]
    fn test_type_inference_boolean() {
        assert!(analyze_code("function main(): void { var x = true; }").is_ok());
    }

    #[test]
    fn test_type_inference_binary_op() {
        assert!(analyze_code("function main(): void { var x = 1 + 2; }").is_ok());
    }

    // ============ TYPE CHECKING TESTS ============

    #[test]
    fn test_type_check_assignment_match() {
        assert!(analyze_code("function main(): void { var x: i32 = 42; }").is_ok());
    }

    #[test]
    fn test_type_check_assignment_mismatch() {
        let result = analyze_code("function main(): void { var x: i32 = \"hello\"; }");
        assert!(result.is_err());
    }

    #[test]
    fn test_type_check_numeric_widening() {
        assert!(analyze_code("function main(): void { var x: i32 = 5; var y: i64 = x; }").is_ok());
    }

    #[test]
    fn test_type_check_condition_must_be_bool() {
        let result = analyze_code("function main(): void { if (42) { } }");
        assert!(result.is_err());
    }

    #[test]
    fn test_type_check_condition_bool_ok() {
        assert!(analyze_code("function main(): void { if (true) { } }").is_ok());
    }

    #[test]
    fn test_type_check_arithmetic_requires_numeric() {
        let result = analyze_code("function main(): void { var x = \"hello\" + 5; }");
        assert!(result.is_err());
    }

    // ============ BINARY OPERATOR TESTS ============

    #[test]
    fn test_binary_arithmetic_operators() {
        assert!(analyze_code("function main(): void { var a = 1 + 2; var b = 3 - 4; var c = 5 * 6; var d = 7 / 8; var e = 9 % 10; }").is_ok());
    }

    #[test]
    fn test_binary_comparison_operators() {
        assert!(analyze_code("function main(): void { var a = 1 == 2; var b = 3 != 4; var c = 5 < 6; var d = 7 > 8; var e = 9 <= 10; var f = 11 >= 12; }").is_ok());
    }

    #[test]
    fn test_binary_logical_operators() {
        assert!(analyze_code(
            "function main(): void { var a = true && false; var b = true || false; }"
        )
        .is_ok());
    }

    #[test]
    fn test_logical_operators_require_bool() {
        let result = analyze_code("function main(): void { var x = 1 && 2; }");
        assert!(result.is_err());
    }

    // ============ SCOPE AND SHADOWING TESTS ============

    #[test]
    fn test_variable_scope_basic() {
        assert!(analyze_code("function main(): void { { var x = 1; } }").is_ok());
    }

    #[test]
    #[ignore] // TODO: scope tracking not yet fully implemented
    fn test_variable_shadowing_allowed() {
        assert!(analyze_code("function main(): void { var x = 1; { var x = 2; } }").is_ok());
    }

    #[test]
    fn test_duplicate_variable_same_scope() {
        let result = analyze_code("function main(): void { var x = 1; var x = 2; }");
        assert!(result.is_err());
    }

    // ============ FUNCTION CALL TESTS ============

    #[test]
    fn test_function_call_existing() {
        assert!(analyze_code(
            "function foo(): i32 { return 42; } function main(): void { var x = foo(); }"
        )
        .is_ok());
    }

    #[test]
    #[ignore] // TODO: function call validation not yet implemented
    fn test_function_call_undefined() {
        let result = analyze_code("function main(): void { var x = undefined_func(); }");
        assert!(result.is_err());
    }

    // ============ RETURN TYPE TESTS ============

    #[test]
    fn test_return_type_matches() {
        assert!(analyze_code("function getValue(): i32 { return 42; }").is_ok());
    }

    #[test]
    fn test_return_type_mismatch() {
        let result = analyze_code("function getValue(): i32 { return \"hello\"; }");
        assert!(result.is_err());
    }

    #[test]
    fn test_return_void_explicit() {
        assert!(analyze_code("function main(): void { return; }").is_ok());
    }

    // ============ CONTROL FLOW TESTS ============

    #[test]
    fn test_break_in_loop() {
        assert!(
            analyze_code("function main(): void { for (var i = 0; i < 10; i++) { break; } }")
                .is_ok()
        );
    }

    #[test]
    fn test_break_outside_loop() {
        let result = analyze_code("function main(): void { break; }");
        assert!(result.is_err());
    }

    #[test]
    fn test_continue_in_loop() {
        assert!(analyze_code(
            "function main(): void { for (var i = 0; i < 10; i++) { continue; } }"
        )
        .is_ok());
    }

    #[test]
    fn test_continue_outside_loop() {
        let result = analyze_code("function main(): void { continue; }");
        assert!(result.is_err());
    }

    // ============ MUTABILITY TESTS ============

    #[test]
    fn test_mutable_variable_modification() {
        assert!(analyze_code("function main(): void { mut x = 42; x = 100; }").is_ok());
    }

    #[test]
    #[ignore] // TODO: mutability checking not yet implemented
    fn test_immutable_variable_modification() {
        let result = analyze_code("function main(): void { immut x = 42; x = 100; }");
        assert!(result.is_err());
    }

    // ============ COMPLEX TYPE TESTS ============

    #[test]
    fn test_array_initialization() {
        assert!(analyze_code("function main(): void { var arr = [1, 2, 3]; }").is_ok());
    }

    #[test]
    fn test_struct_instantiation() {
        assert!(analyze_code("struct Point { x: i32; y: i32; } function main(): void { var p = Point { x: 1, y: 2 }; }").is_ok());
    }

    // ============ EXPRESSION TESTS ============

    #[test]
    fn test_nested_arithmetic() {
        assert!(analyze_code("function main(): void { var x = (1 + 2) * (3 - 4); }").is_ok());
    }

    #[test]
    fn test_ternary_expression() {
        assert!(analyze_code("function main(): void { var x = true ? 1 : 2; }").is_ok());
    }

    #[test]
    #[ignore] // TODO: ternary condition type checking not yet implemented
    fn test_ternary_condition_must_be_bool() {
        let result = analyze_code("function main(): void { var x = 42 ? 1 : 2; }");
        assert!(result.is_err());
    }

    // ============ DECLARATION COLLECTION TESTS ============

    #[test]
    fn test_multiple_function_declarations() {
        assert!(analyze_code("function foo(): i32 { return 1; } function bar(): i32 { return 2; } function main(): void { }").is_ok());
    }

    #[test]
    fn test_forward_reference_to_function() {
        assert!(analyze_code(
            "function main(): void { var x = foo(); } function foo(): i32 { return 42; }"
        )
        .is_ok());
    }

    #[test]
    fn test_struct_declaration() {
        assert!(analyze_code("struct User { name: string; age: i32; }").is_ok());
    }

    #[test]
    fn test_class_declaration() {
        assert!(analyze_code("class Counter { value: i32; }").is_ok());
    }

    #[test]
    fn test_interface_declaration() {
        assert!(analyze_code("interface Drawable { draw(): void; }").is_ok());
    }

    // ============ GLOBAL SCOPE TESTS ============

    #[test]
    fn test_global_variable() {
        assert!(analyze_code(
            "var global_x: i32 = 10; function main(): void { var local = global_x; }"
        )
        .is_ok());
    }

    #[test]
    fn test_undefined_global_variable() {
        let result = analyze_code("function main(): void { var x = undefined_global; }");
        assert!(result.is_err());
    }
}
