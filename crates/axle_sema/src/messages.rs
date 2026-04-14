//! Semantic analysis error and warning messages.
//!
//! Centralizes all error message strings used by the analyzer. This makes them:
//! - Searchable and maintainable in one place
//! - Easy to localize or adjust wording consistently
//! - Uniform across all passes (type checking, type inference, etc.)

// ============================================================================
// Type Mismatch Errors
// ============================================================================

pub const ERR_TYPE_MISMATCH: &str = "Type mismatch: expected {}, found {}";
pub const ERR_MATCH_ARM_TYPE_MISMATCH: &str = "Match arm type mismatch: expected {}, found {}";
pub const ERR_ARRAY_ELEMENT_TYPE_MISMATCH: &str = "Array element type mismatch: expected {}, found {}";
pub const ERR_ARG_TYPE_MISMATCH: &str = "Argument {} type mismatch: expected {}, found {}";

// ============================================================================
// Condition and Type Checking
// ============================================================================

pub const ERR_IF_CONDITION_MUST_BE_BOOL: &str = "If condition must be bool";
pub const ERR_WHILE_CONDITION_MUST_BE_BOOL: &str = "While condition must be boolean";
pub const ERR_FOR_CONDITION_MUST_BE_BOOL: &str = "For loop condition must be bool";
pub const ERR_TERNARY_CONDITION_MUST_BE_BOOL: &str = "Ternary condition must be bool";

// ============================================================================
// Return Statements
// ============================================================================

pub const ERR_MISSING_RETURN_VALUE: &str = "Missing return value";

// ============================================================================
// Arithmetic Operations
// ============================================================================

pub const ERR_ARITHMETIC_REQUIRES_NUMERIC: &str = "Arithmetic operator requires numeric types";
pub const ERR_ARITHMETIC_REQUIRES_NUMERIC_OR_STRING: &str =
    "Arithmetic operator requires numeric or string types";
pub const ERR_LOGICAL_REQUIRES_BOOL: &str = "Logical operator requires bool types";

// ============================================================================
// Operator Type Errors
// ============================================================================

pub const ERR_LOGICAL_NOT_REQUIRES_BOOL: &str = "Logical not requires bool type";
pub const ERR_NEGATION_REQUIRES_NUMERIC: &str = "Negation requires numeric type";
pub const ERR_BITWISE_NOT_REQUIRES_INTEGER: &str = "Bitwise not requires integer type";
pub const ERR_CANNOT_COMPARE_INCOMPATIBLE: &str = "Cannot compare incompatible types";
pub const ERR_COMPARISON_REQUIRES_ORDERED: &str = "Comparison requires ordered types";

// ============================================================================
// Arrays and Collections
// ============================================================================

pub const ERR_ARRAY_SIZE_EXCEEDS_U64: &str = "Array size exceeds u64 range";
pub const ERR_CANNOT_ITERATE_UNKNOWN_ARRAY_SIZE: &str = "Cannot iterate over array of unknown size";
pub const ERR_CANNOT_ITERATE_NON_ARRAY: &str = "For-of can only iterate over arrays, got: {}";
pub const ERR_CANNOT_ITERATE_NON_ITERABLE: &str = "Cannot iterate over non-iterable type: {}";

// ============================================================================
// Memory Operations
// ============================================================================

pub const ERR_MALLOC_COUNT_MUST_BE_NUMERIC: &str = "Malloc count must be numeric";

// ============================================================================
// Functions and Calls
// ============================================================================

pub const ERR_UNDEFINED_FUNCTION: &str = "Undefined function: {}";
pub const ERR_FUNCTION_ARGUMENT_COUNT_MISMATCH: &str =
    "Function {} expects {} arguments, got {}";
pub const ERR_FUNCTION_ARGUMENT_TYPE_MISMATCH: &str =
    "Argument type mismatch in call to {}: expected {}, got {}";

// ============================================================================
// Variables and Assignment
// ============================================================================

pub const ERR_UNDEFINED_VARIABLE: &str = "Undefined variable: {}";
pub const ERR_CANNOT_ASSIGN_IMMUTABLE: &str = "Cannot assign to immutable variable";

// ============================================================================
// Module and Import Resolution
// ============================================================================

pub const ERR_UNKNOWN_STDLIB_MODULE: &str = "Unknown stdlib module: {}";
pub const ERR_DUPLICATE_IMPORT: &str = "Duplicate import: {}";
