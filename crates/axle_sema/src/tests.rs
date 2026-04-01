#[cfg(test)]
mod semantic_analysis_tests {
    use crate::*;
    use axle_lexer::tokenize;
    use axle_parser::parse;

    fn analyze_source(source: &str) -> SemanticResult<TypedProgram> {
        let tokens = tokenize(source).map_err(|_| vec![])?;
        let program = parse(tokens).map_err(|_| vec![])?;
        analyze(&program)
    }

    // PASS 1: NAME RESOLUTION
    #[test]
    fn test_basic_function() {
        assert!(analyze_source("function main(): void { }").is_ok());
    }

    #[test]
    fn test_struct_declaration() {
        assert!(analyze_source("struct Point { x: i32; y: i32; }").is_ok());
    }

    #[test]
    fn test_class_declaration() {
        assert!(analyze_source("class Counter { value: i32; }").is_ok());
    }

    // PASS 2: TYPE CHECKING
    #[test]
    fn test_int_literal() {
        assert!(analyze_source("function main(): void { var x = 42; }").is_ok());
    }

    #[test]
    fn test_return_type_check() {
        let result = analyze_source("function getValue(): i32 { return 42; }");
        assert!(result.is_ok());
    }

    #[test]
    fn test_var_type_annotation() {
        assert!(analyze_source("function main(): void { var x: i32 = 42; }").is_ok());
    }

    // Binary operators
    #[test]
    fn test_addition() {
        assert!(analyze_source("function main(): void { var x = 1 + 2; }").is_ok());
    }

    #[test]
    fn test_subtraction() {
        assert!(analyze_source("function main(): void { var x = 5 - 3; }").is_ok());
    }

    #[test]
    fn test_multiplication() {
        assert!(analyze_source("function main(): void { var x = 3 * 4; }").is_ok());
    }

    #[test]
    fn test_division() {
        assert!(analyze_source("function main(): void { var x = 10 / 2; }").is_ok());
    }

    // Comparisons
    #[test]
    fn test_equality() {
        assert!(analyze_source("function main(): void { var x = 1 == 1; }").is_ok());
    }

    #[test]
    fn test_less_than() {
        assert!(analyze_source("function main(): void { var x = 1 < 2; }").is_ok());
    }

    #[test]
    fn test_greater_than() {
        assert!(analyze_source("function main(): void { var x = 2 > 1; }").is_ok());
    }

    // Logical operators
    #[test]
    fn test_logical_and() {
        assert!(analyze_source("function main(): void { var x = true && false; }").is_ok());
    }

    #[test]
    fn test_logical_or() {
        assert!(analyze_source("function main(): void { var x = true || false; }").is_ok());
    }

    // Control flow
    #[test]
    fn test_if_bool_condition() {
        assert!(analyze_source("function main(): void { if (true) { } }").is_ok());
    }

    #[test]
    fn test_break_in_loop() {
        assert!(analyze_source("function main(): void { for (;;) { break; } }").is_ok());
    }

    #[test]
    fn test_break_outside_loop() {
        assert!(analyze_source("function main(): void { break; }").is_err());
    }

    // Scoping
    #[test]
    fn test_variable_shadowing() {
        let src = "function main(): void { var x = 1; if (true) { var x = 2; } }";
        assert!(analyze_source(src).is_ok());
    }

    #[test]
    fn test_duplicate_var() {
        let src = "function main(): void { var x = 1; var x = 2; }";
        assert!(analyze_source(src).is_err());
    }

    // Error cases
    #[test]
    fn test_undefined_var() {
        assert!(analyze_source("function main(): void { var x = y; }").is_err());
    }

    #[test]
    fn test_if_non_bool() {
        assert!(analyze_source("function main(): void { if (42) { } }").is_err());
    }

    #[test]
    fn test_arithmetic_string() {
        assert!(analyze_source("function main(): void { var x = \"a\" + 5; }").is_err());
    }
}
