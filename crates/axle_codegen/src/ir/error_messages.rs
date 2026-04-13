//! LLVM code generation error messages.
//!
//! Centralizes all error message strings used in IR generation to prevent
//! magic strings scattered throughout the codebase.

// ============================================================================
// Context & Control Flow Errors
// ============================================================================

pub const ERR_NO_CURRENT_FUNCTION: &str = "No current function context";
pub const ERR_NO_CURRENT_BLOCK: &str = "No current block";
pub const ERR_NO_INSERT_BLOCK: &str = "No insert block";
pub const ERR_BUILDER_NO_CURRENT_BLOCK: &str = "Builder has no current block";
pub const ERR_NO_ENTRY_BLOCK: &str = "No entry block";

pub const ERR_BREAK_OUTSIDE_LOOP: &str = "Break outside loop";
pub const ERR_CONTINUE_OUTSIDE_LOOP: &str = "Continue outside loop";
pub const ERR_IF_OUTSIDE_FUNCTION: &str = "If statement outside function context";
pub const ERR_MATCH_OUTSIDE_FUNCTION: &str = "Match outside function context";
pub const ERR_WHILE_OUTSIDE_FUNCTION: &str = "While loop outside function context";
pub const ERR_FOR_OUTSIDE_FUNCTION: &str = "For loop outside function context";
pub const ERR_DO_WHILE_OUTSIDE_FUNCTION: &str = "Do-while loop outside function context";
pub const ERR_SWITCH_OUTSIDE_FUNCTION: &str = "Switch outside function context";

// ============================================================================
// Allocation & Memory Errors
// ============================================================================

pub const ERR_FAILED_ALLOCA: &str = "Failed to build alloca";
pub const ERR_FAILED_ALLOC_ARRAY: &str = "Failed to allocate array";
pub const ERR_FAILED_ALLOC_STRUCT: &str = "Failed to allocate struct";
pub const ERR_FAILED_ALLOC_DESTRUCTURE_STRUCT: &str = "Failed to allocate destructure struct";
pub const ERR_FAILED_ALLOC_DESTRUCTURE_TUPLE: &str = "Failed to allocate destructure tuple";

pub const ERR_FAILED_STORE_PARAMETER: &str = "Failed to store parameter value";
pub const ERR_FAILED_STORE_VARIABLE: &str = "Failed to store to variable";
pub const ERR_FAILED_STORE_ASSIGNED: &str = "Failed to store assigned value";
pub const ERR_FAILED_STORE_FIELD: &str = "Failed to store field value";
pub const ERR_FAILED_STORE_ARRAY_ELEM: &str = "Failed to store array element";
pub const ERR_FAILED_STORE_STRUCT_DESTRUCTURE: &str = "Failed to store destructure struct value";
pub const ERR_FAILED_STORE_TUPLE_DESTRUCTURE: &str = "Failed to store destructure tuple value";
pub const ERR_FAILED_STORE_EXCEPTION: &str = "Failed to store exception value";
pub const ERR_FAILED_STORE_LAMBDA_PARAM: &str = "Failed to store lambda parameter";
pub const ERR_FAILED_STORE_INC_DEC: &str = "Failed to store incremented/decremented value";
pub const ERR_FAILED_STORE_UNSET: &str = "Failed to store null value for unset";

pub const ERR_FAILED_LOAD_FIELD: &str = "Failed to load field value";
pub const ERR_FAILED_LOAD_ARRAY_ELEM: &str = "Failed to load array element";
pub const ERR_FAILED_LOAD_INC_DEC: &str = "Failed to load value for increment/decrement";
pub const ERR_FAILED_LOAD_THIS: &str = "Failed to load this pointer";

// ============================================================================
// GEP (GetElementPtr) Errors
// ============================================================================

pub const ERR_FAILED_GEP_FIELD: &str = "Failed to compute field pointer";
pub const ERR_FAILED_GEP_ARRAY_ELEM: &str = "Failed to compute array element pointer";

// ============================================================================
// Type Operations & Casting
// ============================================================================

pub const ERR_FAILED_INT_CAST_FLOAT: &str = "Failed to convert integer to float";
pub const ERR_FAILED_FLOAT_CAST_INT: &str = "Failed to convert float to integer";
pub const ERR_FAILED_CAST_FLOAT: &str = "Failed to cast float";
pub const ERR_FAILED_SIGN_EXTEND: &str = "Failed to sign-extend integer";
pub const ERR_FAILED_TRUNCATE: &str = "Failed to truncate integer";
pub const ERR_FAILED_BITCAST: &str = "Failed to bitcast pointer";

pub const ERR_FAILED_MALLOC_SIZE: &str = "Failed to calculate malloc size";

// ============================================================================
// Arithmetic & Logical Operations
// ============================================================================

pub const ERR_FAILED_INCREMENT: &str = "Failed to increment value";
pub const ERR_FAILED_DECREMENT: &str = "Failed to decrement value";

pub const ERR_BITWISE_NOT_APPLICABLE_TO_FLOATS: &str = "Bitwise operators not applicable to floats";
pub const ERR_SHIFT_NOT_APPLICABLE_TO_FLOATS: &str = "Shift operators not applicable to floats";
pub const ERR_LOGICAL_OPS_ON_FLOATS: &str =
    "Logical operators (&&, ||) on floats must be handled at sema level";

// ============================================================================
// Control Flow & Branching
// ============================================================================

pub const ERR_FAILED_BRANCH_UNCONDITIONAL: &str = "Failed to branch to loop condition";
pub const ERR_FAILED_BUILD_CONDITION: &str = "Failed to build condition";
pub const ERR_FAILED_BRANCH_CONDITIONAL: &str = "Failed to branch on condition";
pub const ERR_FAILED_BRANCH_MATCHING_ARM: &str = "Failed to branch to matching arm";
pub const ERR_FAILED_BRANCH_LAST_ARM: &str = "Failed to branch to last arm";

pub const ERR_FAILED_BUILD_RETURN: &str = "Failed to build return";
pub const ERR_FAILED_BUILD_VOID_RETURN: &str = "Failed to build void return";
pub const ERR_FAILED_BUILD_LAMBDA_RETURN: &str = "Failed to build lambda return";
pub const ERR_FAILED_EMIT_UNREACHABLE: &str = "Failed to emit unreachable";
pub const ERR_FAILED_EMIT_BRANCH_TARGET: &str = "Failed to emit branch to target block";

pub const ERR_FAILED_BUILD_SWITCH: &str = "Failed to build switch instruction";
pub const ERR_FAILED_CREATE_PHI: &str = "Failed to create phi node";

// ============================================================================
// Function & Method Calls
// ============================================================================

pub const ERR_FAILED_CALL_METHOD: &str = "Failed to emit method call";
pub const ERR_FAILED_CALL_VOID_FUNCTION: &str = "Failed to emit void function call";
pub const ERR_FAILED_CALL_CONSTRUCTOR: &str = "Failed to emit constructor call";
pub const ERR_FAILED_CALL_PARENT_CONSTRUCTOR: &str = "Failed to emit parent constructor call";
pub const ERR_FAILED_CALL_VARIANT_FUNCTION: &str = "Failed to call variant function";

// ============================================================================
// Built-in Function Calls (Runtime)
// ============================================================================

pub const ERR_FAILED_MALLOC: &str = "Failed to emit malloc call";
pub const ERR_FAILED_ARENA_ALLOC: &str = "Failed to emit arena_allocate call";
pub const ERR_FAILED_STRING_CONCAT: &str = "Failed to emit string concat call";
pub const ERR_FAILED_INT_TO_STRING: &str = "Failed to emit int to string call";
pub const ERR_FAILED_FLOAT_TO_STRING: &str = "Failed to emit float to string call";
pub const ERR_FAILED_BOOL_TO_STRING: &str = "Failed to emit bool to string call";
pub const ERR_FAILED_CHAR_TO_STRING: &str = "Failed to emit char to string call";
pub const ERR_FAILED_REFCOUNT_INCREMENT: &str = "Failed to emit refcount_increment call";
pub const ERR_FAILED_REFCOUNT_DECREMENT: &str = "Failed to emit refcount_decrement call";
pub const ERR_FAILED_SPAWN: &str = "Failed to emit spawn call";
pub const ERR_FAILED_AWAIT: &str = "Failed to emit await call";
pub const ERR_FAILED_THROW: &str = "Failed to emit throw call";

// ============================================================================
// Type Validation Errors
// ============================================================================

pub const ERR_CANNOT_ITERATE_UNKNOWN_SIZE: &str = "Cannot iterate over array of unknown size";
pub const ERR_INDEX_REQUIRES_ARRAY: &str = "Index access requires array type";
pub const ERR_FIELD_ON_NON_POINTER: &str = "Field access on non-pointer struct value";
pub const ERR_METHOD_ON_NON_STRUCT: &str = "Method call on non-struct type";

pub const ERR_ONLY_ADDRESS_OF_IDENTIFIERS: &str =
    "Can only take address of identifiers (MVP limitation)";
pub const ERR_ONLY_DIRECT_CALLS_MVP: &str = "Only direct function calls supported (MVP limitation)";

// ============================================================================
// Data Structure Errors
// ============================================================================

pub const ERR_EMPTY_ARRAY_INIT: &str = "Empty array initialization not yet supported";
pub const ERR_MATCH_NO_ARMS: &str = "Match expression with no arms";
pub const ERR_MATCH_NO_CURRENT_BLOCK: &str = "No current basic block for match";
pub const ERR_ENUM_VARIANT_NOT_IMPLEMENTED: &str = "Enum variant matching not yet implemented";
pub const ERR_NON_CONSTANT_SWITCH: &str = "Non-constant switch cases not yet supported";

pub const ERR_SCOPED_PATH_NOT_IDENTIFIER: &str = "Scoped path namespace must be identifier";

// ============================================================================
// Variable & Declaration Errors
// ============================================================================

pub const ERR_UNSET_ONLY_VARIABLES: &str = "unset only valid on variables";
pub const ERR_NESTED_DECL_NOT_SUPPORTED: &str = "This declaration type cannot be nested";
pub const ERR_ONLY_DEFER_FREE: &str = "Only defer free() is supported";
pub const ERR_INC_DEC_INVALID_TYPE: &str = "inc_dec_constant: invalid type";
pub const ERR_INC_DEC_ARRAY_FIELD_NOT_SUPPORTED: &str =
    "Increment/decrement on array elements and fields not yet supported";
pub const ERR_FIELD_ACCESS_REQUIRES_NAMED: &str = "Field access requires named type";
pub const ERR_UNKNOWN_STRUCT_PREFIX: &str = "Unknown struct: ";

// ============================================================================
// Constructor & Scope Errors
// ============================================================================

pub const ERR_SUPER_OUTSIDE_CONSTRUCTOR: &str =
    "super() call not in a constructor (function name should end with _new)";
pub const ERR_SUPER_OUTSIDE_FUNCTION: &str = "super() call outside of function context";
pub const ERR_SUPER_NO_SELF: &str = "super() call outside of constructor (no 'self' in scope)";
pub const ERR_THIS_OUTSIDE_METHOD: &str = "'this' used outside method context";

// ============================================================================
// Built-in Print & IO
// ============================================================================

pub const ERR_PRINT_NO_ARGS: &str = "print() requires at least one argument";
pub const ERR_PRINT_ONE_ARG_ONLY: &str = "print() takes exactly one argument (MVP)";
pub const ERR_PRINT_TYPE_NOT_RESOLVED: &str = "print() argument type not resolved in type map";

// ============================================================================
// Runtime Function Return Errors
// ============================================================================

pub const ERR_MALLOC_VOID: &str = "malloc returned void";
pub const ERR_ARENA_ALLOC_VOID: &str = "arena_allocate returned void";
pub const ERR_SPAWN_VOID: &str = "spawn returned void";
pub const ERR_AWAIT_VOID: &str = "await returned void";
pub const ERR_STRING_CONCAT_VOID: &str = "string concat returned void";
pub const ERR_VARIANT_FUNC_VOID: &str = "Variant function returned void";
pub const ERR_METHOD_CALL_VOID: &str = "Method call returned void";

// ============================================================================
// Parsing & AST Errors
// ============================================================================

pub const ERR_EXPRESSION_PARSING_FAILED: &str = "Expression parsing failed (error node)";

// ============================================================================
// String Extraction & Comparison Errors
// ============================================================================

pub const ERR_FAILED_EXTRACT_S1_PTR: &str = "Failed to extract s1 pointer";
pub const ERR_FAILED_EXTRACT_S1_LEN: &str = "Failed to extract s1 length";
pub const ERR_FAILED_EXTRACT_S2_PTR: &str = "Failed to extract s2 pointer";
pub const ERR_FAILED_EXTRACT_S2_LEN: &str = "Failed to extract s2 length";
pub const ERR_FAILED_COMPARE_MATCH_VAL: &str = "Failed to compare match values";

// ============================================================================
// Additional Match/Branching Errors
// ============================================================================

pub const ERR_FAILED_BRANCH_MATCH: &str = "Failed to branch on match condition";

// ============================================================================
// Binary Operations — Integer Arithmetic
// ============================================================================

pub const ERR_INT_ADD: &str = "Failed to build int add";
pub const ERR_INT_SUB: &str = "Failed to build int subtract";
pub const ERR_INT_MUL: &str = "Failed to build int multiply";
pub const ERR_INT_DIV: &str = "Failed to build int divide";
pub const ERR_INT_MOD: &str = "Failed to build int modulo";

// ============================================================================
// Binary Operations — Integer Comparison & Logical
// ============================================================================

pub const ERR_INT_CMP: &str = "Failed to build int compare";
pub const ERR_INT_AND: &str = "Failed to build int bitwise and";
pub const ERR_INT_OR: &str = "Failed to build int bitwise or";
pub const ERR_INT_XOR: &str = "Failed to build int bitwise xor";
pub const ERR_INT_SHL: &str = "Failed to build int left shift";
pub const ERR_INT_SHR: &str = "Failed to build int right shift";

// ============================================================================
// Binary Operations — Float Arithmetic & Comparison
// ============================================================================

pub const ERR_FLOAT_ADD: &str = "Failed to build float add";
pub const ERR_FLOAT_SUB: &str = "Failed to build float subtract";
pub const ERR_FLOAT_MUL: &str = "Failed to build float multiply";
pub const ERR_FLOAT_DIV: &str = "Failed to build float divide";
pub const ERR_FLOAT_CMP: &str = "Failed to build float compare";
pub const ERR_FLOAT_MOD: &str = "Failed to build float mod";

// ============================================================================
// Unary Operations
// ============================================================================

pub const ERR_INT_NEG: &str = "Failed to negate integer";
pub const ERR_FLOAT_NEG: &str = "Failed to negate float";
pub const ERR_LOGICAL_NOT: &str = "Failed to logical not";
pub const ERR_BITWISE_NOT: &str = "Failed to bitwise not";

// ============================================================================
// Control Flow — Return Statements
// ============================================================================

pub const ERR_BUILD_RETURN_VALUE: &str = "Failed to build return with value";
pub const ERR_EMIT_COND_BRANCH: &str = "Failed to emit conditional branch";
pub const ERR_EMIT_BREAK_BRANCH: &str = "Failed to emit break branch";
pub const ERR_EMIT_CONTINUE_BRANCH: &str = "Failed to emit continue branch";
pub const ERR_WHILE_COND_BRANCH: &str = "Failed to emit loop condition branch";

// ============================================================================
// Output & Printf
// ============================================================================

pub const ERR_EXTRACT_STRING_PTR: &str = "Failed to extract string pointer";
pub const ERR_EXTRACT_FMT_PTR: &str = "Failed to extract format string pointer";
pub const ERR_EMIT_PRINTF: &str = "Failed to emit printf call";
pub const ERR_EXTRACT_NEWLINE_PTR: &str = "Failed to extract newline pointer";
pub const ERR_EMIT_PRINTF_NEWLINE: &str = "Failed to emit printf_0 newline call";

// ============================================================================
// Variables & Initialization
// ============================================================================

pub const ERR_STORE_VAR_INIT: &str = "Failed to store variable initializer";
pub const ERR_EMIT_FREE: &str = "Failed to emit free call";
pub const ERR_EMIT_DEFERRED_FREE: &str = "Failed to emit deferred free call";

// ============================================================================
// Loop Operations
// ============================================================================

pub const ERR_LOOP_COUNTER_INIT: &str = "Failed to initialize loop counter";
pub const ERR_LOOP_COUNTER_LOAD: &str = "Failed to load loop counter";
pub const ERR_LOOP_COUNTER_STORE: &str = "Failed to store loop counter";
pub const ERR_LOOP_BRANCH_COND: &str = "Failed to branch to loop condition";
pub const ERR_LOOP_BRANCH_BODY: &str = "Failed to branch to loop body";

// ============================================================================
// Additional Loop & Range Errors
// ============================================================================

pub const ERR_ARRAY_LOOP_OUTSIDE_FUNCTION: &str = "Array loop outside function context";
pub const ERR_RANGE_LOOP_OUTSIDE_FUNCTION: &str = "Range loop outside function context";
pub const ERR_FAILED_CAST_RANGE_START_I64: &str = "Failed to cast range start to i64";
pub const ERR_FAILED_CAST_RANGE_END_I64: &str = "Failed to cast range end to i64";

// ============================================================================
// Expression & Type Checking Errors
// ============================================================================

pub const ERR_FUNCTION_CALL_RETURNED_VOID: &str = "Function call returned void but value expected";
pub const ERR_FAILED_DEREF_POINTER: &str = "Failed to dereference pointer";
pub const ERR_FAILED_BUILD_TERNARY: &str = "Failed to build ternary select";
pub const ERR_FAILED_ALLOC_TUPLE: &str = "Failed to allocate tuple";
pub const ERR_FAILED_NEGATE_TYPE_CHECK: &str = "Failed to negate type check";

// ============================================================================
// Destructuring Errors
// ============================================================================

pub const ERR_DESTRUCTURE_MISMATCH: &str = "Destructuring mismatch";
pub const ERR_DESTRUCTURE_UNKNOWN_STRUCT: &str = "Unknown struct type for destructuring";
pub const ERR_DESTRUCTURE_UNKNOWN_FIELD: &str = "Unknown field on struct";
pub const ERR_DESTRUCTURE_EXTRACT_FIELD: &str = "Failed to extract destructure field";
pub const ERR_DESTRUCTURE_LOAD_FIELD: &str = "Failed to load destructure field";
pub const ERR_DESTRUCTURE_STORE_FIELD: &str = "Failed to store destructure field";
pub const ERR_DESTRUCTURE_NON_TUPLE: &str = "Cannot destructure non-tuple type";
