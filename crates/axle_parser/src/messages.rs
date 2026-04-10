//! Error messages catalog for parser
//! Centralizes all error messages for consistency, localization, and maintenance.

// === For-loop messages ===
pub const ERR_EXPECTED_OF_OR_IN: &str = "Expected 'of' or 'in' in for-of/for-in loop";
pub const ERR_FOR_PATTERN_EXPECTED_CLOSE: &str = "Expected identifier in destructuring pattern";
pub const ERR_TRY_MUST_HAVE_CATCH: &str = "try statement must have at least one catch block";

// === Import/module messages ===
pub const ERR_EXPECTED_MODULE_SOURCE: &str = "Expected module source string";
pub const ERR_IMPORT_RESOLUTION: &str = "Import resolution not yet implemented";

// === Field/struct messages ===
pub const ERR_EXPECTED_FUNCTION_IN_CLASS: &str = "Expected function in class method";
pub const ERR_FIELD_INITIALIZERS_NOT_SUPPORTED: &str =
    "Field initializers are not yet supported. Use constructor instead.";
pub const ERR_EXPECTED_CLOSE_IN_INTERFACE: &str = "Expected closing brace in interface declaration";

// === Declaration messages ===
pub const ERR_EXPECTED_DECL: &str = "Expected declaration";
pub const ERR_EXPECTED_TYPE_AFTER_ASYNC: &str = "Expected type after 'async'";
pub const ERR_WHERE_CLAUSES_UNIMPLEMENTED: &str = "'where' clauses are not yet supported (phase 05)";
pub const HINT_WHERE_CLAUSES: &str = "remove the 'where' clause";
pub const ERR_EXPECTED_FUNCTION_IN_IMPL: &str = "Expected function declaration in impl block";

// === Expression messages ===
pub const ERR_NOT_BINARY_OPERATOR: &str = "Not a binary operator: {:?}";
pub const ERR_EXPECTED_MATCH_EXPR: &str = "Expected expression after match value";

// === Pattern messages ===
pub const ERR_EXPECTED_IDENTIFIER_IN_PATTERN: &str = "Expected identifier in destructuring pattern";
pub const ERR_PATTERN_CANNOT_BE_EMPTY: &str = "Pattern cannot be empty";

// === General syntax messages ===
pub const ERR_EXPECTED_IDENTIFIER: &str = "Expected identifier";
pub const ERR_EXPECTED_LBRACE: &str = "Expected opening brace '{'";
pub const ERR_EXPECTED_RBRACE: &str = "Expected closing brace '}'";
pub const ERR_EXPECTED_LPAREN: &str = "Expected opening parenthesis '('";
pub const ERR_EXPECTED_RPAREN: &str = "Expected closing parenthesis ')'";
pub const ERR_EXPECTED_COLON: &str = "Expected colon ':'";
pub const ERR_EXPECTED_SEMICOLON: &str = "Expected semicolon ';'";
pub const ERR_EXPECTED_COMMA: &str = "Expected comma ','";

// === Helper to format "Expected X" messages ===
pub fn expected(token_name: &str) -> String {
    format!("Expected {}", token_name)
}
