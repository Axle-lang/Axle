//! Error messages catalog for parser
//! Centralizes all error messages for consistency, localization, and maintenance.

// === For-loop messages ===
pub const ERR_EXPECTED_OF_OR_IN: &str = "Expected 'of' or 'in' in for-of/for-in loop";
pub const ERR_FOR_PATTERN_EXPECTED_CLOSE: &str = "Expected identifier in destructuring pattern";
pub const ERR_TRY_MUST_HAVE_CATCH: &str = "try statement must have at least one catch block";

// === Import/module messages ===
pub const ERR_EXPECTED_MODULE_SOURCE: &str = "Expected module source string";
/// `import { X } from "path";` was retired in favour of Rust-style
/// `use path::X;` — see `.claude/audit/AXLE_IMPORTS_MIGRATION_ROADMAP.md`
/// Phase 6. Keep the token reserved so typing `import` in a source
/// file surfaces a targeted error with a rewrite hint instead of a
/// generic "Expected declaration" message.
pub const ERR_IMPORT_RETIRED: &str =
    "`import { X } from \"path\";` was retired. Rewrite as `use path::X;` \
     (see AXLE_IMPORTS_MIGRATION_ROADMAP.md)";

// === Field/struct messages ===
pub const ERR_EXPECTED_FUNCTION_IN_CLASS: &str = "Expected function in class method";
pub const ERR_FIELD_INITIALIZERS_NOT_SUPPORTED: &str =
    "Field initializers are not yet supported. Use constructor instead.";

// === Declaration messages ===
pub const ERR_EXPECTED_DECL: &str = "Expected declaration";
pub const ERR_EXPECTED_TYPE_AFTER_ASYNC: &str = "Expected type after 'async'";
pub const ERR_WHERE_CLAUSES_UNIMPLEMENTED: &str =
    "'where' clauses are not yet supported (phase 05)";
pub const HINT_WHERE_CLAUSES: &str = "remove the 'where' clause";
pub const ERR_EXPECTED_FUNCTION_IN_IMPL: &str = "Expected function declaration in impl block";

// === Pattern messages ===
pub const ERR_EXPECTED_IDENTIFIER_IN_PATTERN: &str = "Expected identifier in destructuring pattern";
pub const ERR_PATTERN_CANNOT_BE_EMPTY: &str = "Pattern cannot be empty";

// === Expression messages ===
pub const ERR_EXPECTED_LBRACE_AFTER_ASYNC: &str = "Expected '{' after 'async' in expression";
pub const ERR_UNEXPECTED_POSTFIX: &str = "Unexpected postfix operator";
pub const ERR_EXPECTED_LAMBDA_PARAM_NAME: &str = "Expected parameter name in lambda";
pub const ERR_NOT_A_LAMBDA: &str = "Not a lambda expression";

// === Additional pattern and statement messages ===
pub const ERR_EXPECTED_PATTERN: &str = "Expected pattern";
pub const ERR_EXPECTED_MATCH_ARM_SEPARATOR: &str = "Expected ',' or ';' between match arms";
pub const ERR_EXPECTED_FOR_PATTERN: &str =
    "Expected identifier or destructuring pattern in for loop";
pub const ERR_EXPECTED_CASE_OR_DEFAULT: &str = "Expected 'case' or 'default' in switch";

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
