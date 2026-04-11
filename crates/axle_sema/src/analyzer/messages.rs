//! Semantic analysis error and warning messages.
//!
//! Centralizes all error message strings used in type checking and type inference
//! to avoid magic strings scattered throughout the codebase.

// Type mismatch errors
pub const ERR_TYPE_MISMATCH: &str = "Type mismatch: expected {}, found {}";
pub const ERR_MATCH_ARM_TYPE_MISMATCH: &str = "Match arm type mismatch: expected {}, found {}";
pub const ERR_ARRAY_ELEMENT_TYPE_MISMATCH: &str = "Array element type mismatch: expected {}, found {}";
pub const ERR_ARG_TYPE_MISMATCH: &str = "Argument {} type mismatch: expected {}, found {}";

// Control flow type errors
pub const ERR_IF_CONDITION_MUST_BE_BOOL: &str = "If condition must be bool";
pub const ERR_FOR_CONDITION_MUST_BE_BOOL: &str = "For loop condition must be bool";
pub const ERR_TERNARY_CONDITION_MUST_BE_BOOL: &str = "Ternary condition must be bool";

// Assignment errors
pub const ERR_CANNOT_ASSIGN_IMMUTABLE: &str = "Cannot assign to immutable variable '{}'";

// Operator type errors
pub const ERR_LOGICAL_NOT_REQUIRES_BOOL: &str = "Logical not requires bool type";
pub const ERR_NEGATION_REQUIRES_NUMERIC: &str = "Negation requires numeric type";
pub const ERR_BITWISE_NOT_REQUIRES_INTEGER: &str = "Bitwise not requires integer type";
pub const ERR_ARITHMETIC_REQUIRES_NUMERIC_OR_STRING: &str =
    "Arithmetic operator requires numeric or string types";
pub const ERR_ARITHMETIC_REQUIRES_NUMERIC: &str = "Arithmetic operator requires numeric types";
pub const ERR_CANNOT_COMPARE_INCOMPATIBLE: &str = "Cannot compare incompatible types";
pub const ERR_COMPARISON_REQUIRES_ORDERED: &str = "Comparison requires ordered types";
pub const ERR_LOGICAL_REQUIRES_BOOL: &str = "Logical operator requires bool types";

// Array and allocation errors
pub const ERR_ARRAY_SIZE_EXCEEDS_U64: &str = "Array size exceeds u64 range";
pub const ERR_MALLOC_COUNT_MUST_BE_NUMERIC: &str = "Malloc count must be numeric";
