//! LLVM IR instruction labels and synthetic variable names.
//!
//! Centralizes all string constants used as labels in `build_*()` calls,
//! loop block names, and temporary variable names. This prevents typos,
//! makes them searchable in the codebase, and allows bulk renaming.
//!
//! Organization:
//! - Arithmetic ops: `ADD`, `SUB`, `MUL`, `DIV`, `MOD_` + float variants
//! - Comparisons: `EQ`, `NE`, `LT`, `LE`, `GT`, `GE` + float variants
//! - Bitwise ops: `AND`, `OR`, `BITAND`, `BITOR`, `BITXOR`, `SHL`, `SHR`, `NOT`, `BITNOT`
//! - Unary ops: `NEG`, `FNEG`
//! - Struct fields: `RANGE_ALLOCA`, `RANGE_START_PTR`, `RANGE_END_PTR`
//! - Loop variables: `FOR_OF_INDEX`, `FOR_OF_RANGE_INDEX`, `INDEX_VAL`, `INDEX_INC`
//! - Control flow: `THEN_BB`, `ELSE_BB`, `MERGE_BB`, loop condition/body/exit blocks
//! - Printf format strings: `FMT_INT`, `FMT_INT64`, `FMT_FLOAT`, `FMT_STRING`, `FMT_CHAR`, `FMT_NEWLINE`
//! - Constructors: `CONSTRUCTOR_SUFFIX`

// ============================================================================
// Arithmetic Operations
// ============================================================================

pub const ADD: &str = "add";
pub const SUB: &str = "sub";
pub const MUL: &str = "mul";
pub const DIV: &str = "div";
pub const MOD_: &str = "mod"; // "mod" is a Rust keyword, use MOD_ instead

// Float variants
pub const FADD: &str = "fadd";
pub const FSUB: &str = "fsub";
pub const FMUL: &str = "fmul";
pub const FDIV: &str = "fdiv";
pub const FREM: &str = "frem";

// ============================================================================
// Comparison Operations
// ============================================================================

// Integer comparisons
pub const EQ: &str = "eq";
pub const NE: &str = "ne";
pub const LT: &str = "lt";
pub const LE: &str = "le";
pub const GT: &str = "gt";
pub const GE: &str = "ge";

// Float comparisons
pub const FEQ: &str = "feq";
pub const FNE: &str = "fne";
pub const FLT: &str = "flt";
pub const FLE: &str = "fle";
pub const FGT: &str = "fgt";
pub const FGE: &str = "fge";

// ============================================================================
// Bitwise and Shift Operations
// ============================================================================

pub const AND: &str = "and";
pub const OR: &str = "or";
pub const BITAND: &str = "bitand";
pub const BITOR: &str = "bitor";
pub const BITXOR: &str = "bitxor";
pub const SHL: &str = "shl";
pub const SHR: &str = "shr";

// ============================================================================
// Unary Operations
// ============================================================================

pub const NEG: &str = "neg";
pub const FNEG: &str = "fneg";
pub const NOT: &str = "not";
pub const BITNOT: &str = "bitnot";

// ============================================================================
// Struct Field Operations
// ============================================================================

pub const RANGE_ALLOCA: &str = "range_alloca";
pub const RANGE_START_PTR: &str = "range_start_ptr";
pub const RANGE_END_PTR: &str = "range_end_ptr";
pub const TUPLE_ALLOCA: &str = "tuple_alloca";

// ============================================================================
// Loop Variables (Synthetic Names)
// ============================================================================

pub const FOR_OF_INDEX: &str = "__for_of_index";
pub const FOR_OF_RANGE_INDEX: &str = "__for_of_range_index";
pub const FOR_OF_DESTRUCTURE: &str = "__for_of_destructure";
pub const INDEX_VAL: &str = "__index_val";
pub const INDEX_INC: &str = "__index_inc";

// ============================================================================
// Control Flow Blocks
// ============================================================================

pub const THEN_BB: &str = "then";
pub const ELSE_BB: &str = "else";
pub const MERGE_BB: &str = "merge";

pub const WHILE_COND: &str = "while_cond";
pub const WHILE_BODY: &str = "while_body";
pub const WHILE_EXIT: &str = "while_exit";

pub const FOR_COND: &str = "for_cond";
pub const FOR_BODY: &str = "for_body";
pub const FOR_UPDATE: &str = "for_update";
pub const FOR_EXIT: &str = "for_exit";

pub const FOR_OF_COND: &str = "for_of_cond";
pub const FOR_OF_BODY: &str = "for_of_body";
pub const FOR_OF_UPDATE: &str = "for_of_update";
pub const FOR_OF_EXIT: &str = "for_of_exit";

pub const FOR_IN_COND: &str = "for_in_cond";
pub const FOR_IN_BODY: &str = "for_in_body";
pub const FOR_IN_UPDATE: &str = "for_in_update";
pub const FOR_IN_EXIT: &str = "for_in_exit";

pub const FOR_RANGE_COND: &str = "for_range_cond";
pub const FOR_RANGE_BODY: &str = "for_range_body";
pub const FOR_RANGE_UPDATE: &str = "for_range_update";
pub const FOR_RANGE_EXIT: &str = "for_range_exit";

pub const FOR_OF_RANGE_COND: &str = "for_of_range_cond";
pub const FOR_OF_RANGE_BODY: &str = "for_of_range_body";
pub const FOR_OF_RANGE_UPDATE: &str = "for_of_range_update";
pub const FOR_OF_RANGE_EXIT: &str = "for_of_range_exit";

pub const DO_WHILE_BODY: &str = "do_while_body";
pub const DO_WHILE_COND: &str = "do_while_cond";
pub const DO_WHILE_EXIT: &str = "do_while_exit";

// ============================================================================
// Miscellaneous Labels
// ============================================================================

pub const ENTRY: &str = "entry";
pub const SELF: &str = "self";
pub const TERNARY: &str = "ternary";
pub const DEREF: &str = "deref";
pub const TYPE_CHECK_NOT: &str = "type_check_not";

// ============================================================================
// Printf Format Strings
// ============================================================================

pub const FMT_INT: &str = "%d";
pub const FMT_INT64: &str = "%ld";
pub const FMT_FLOAT: &str = "%f";
pub const FMT_STRING: &str = "%s";
pub const FMT_CHAR: &str = "%c";
pub const FMT_NEWLINE: &str = "\n";
pub const FMT_F64_PRECISION: &str = "%.15g";

// ============================================================================
// Printf Call Labels (LLVM debug names)
// ============================================================================

pub const PRINTF_CALL: &str = "axle_printf_call";
pub const PRINTF_NL_CALL: &str = "axle_printf_nl";

// ============================================================================
// Builtin Functions
// ============================================================================

pub const BUILTIN_PRINT: &str = "print";
pub const BUILTIN_PRINTLN: &str = "println";

// ============================================================================
// String Constants
// ============================================================================

pub const STRING_GLOBAL_PREFIX: &str = ".str.";

// ============================================================================
// Constructor Suffix & Special Prefixes
// ============================================================================

pub const CONSTRUCTOR_SUFFIX: &str = "_new";
pub const LAMBDA_PREFIX: &str = "__lambda_";
pub const STDLIB_FFI_PREFIX: &str = "__axle_stdlib_";

// ============================================================================
// Memory & Struct Allocation
// ============================================================================

pub const ARRAY_ALLOCA: &str = "array_alloca";
pub const ARR_ELEM: &str = "arr_elem";
pub const STRUCT_ALLOCA: &str = "struct_alloca";

// ============================================================================
// Switch & Match Control Flow
// ============================================================================

pub const SWITCH_MERGE: &str = "switch_merge";
pub const SWITCH_DEFAULT: &str = "switch_default";
pub const SWITCH_CASE_PREFIX: &str = "switch_case_";
pub const MATCH_MERGE: &str = "match_merge";
pub const MATCH_ARM_PREFIX: &str = "match_arm_";
pub const MATCH_CHECK_PREFIX: &str = "match_check_";

// ============================================================================
// Output & Build System
// ============================================================================

pub const OBJ_FILE_WINDOWS: &str = "module.obj";
pub const OBJ_FILE_UNIX: &str = "module.o";
pub const BUILD_DIR_PREFIX: &str = "build_";
pub const BUILD_BASE_DIR: &str = "axle_build";

// ============================================================================
// Linker Configuration
// ============================================================================

// Linker tools (executables)
pub const LINKER_WINDOWS_CMD: &str = "lld-link.exe";
pub const LINKER_UNIX_CMD: &str = "lld";
pub const LINKER_VERSION_FLAG: &str = "--version";

// Windows-specific flags and defaults
pub const LINKER_ENTRY_POINT_WINDOWS: &str = "/ENTRY:main";
pub const LINKER_SUBSYSTEM_CONSOLE: &str = "/SUBSYSTEM:console";
pub const LINKER_LIB_KERNEL32: &str = "/DEFAULTLIB:kernel32.lib";
pub const LINKER_LIB_NTDLL: &str = "/DEFAULTLIB:ntdll.lib";
pub const LINKER_LIB_USER32: &str = "/DEFAULTLIB:user32.lib";
pub const LINKER_LIB_WS2_32: &str = "/DEFAULTLIB:ws2_32.lib";
pub const LINKER_LIB_ADVAPI32: &str = "/DEFAULTLIB:advapi32.lib";
pub const LINKER_LIB_USERENV: &str = "/DEFAULTLIB:userenv.lib";
pub const LINKER_LIB_UCRT: &str = "/DEFAULTLIB:ucrt.lib";
pub const LINKER_LIB_LIBCMT: &str = "/DEFAULTLIB:libcmt.lib";
pub const LINKER_LIB_MSVCRT: &str = "/DEFAULTLIB:msvcrt.lib";
pub const LINKER_LIB_VCRUNTIME: &str = "/DEFAULTLIB:vcruntime.lib";

// Unix-specific flags
pub const LINKER_ENTRY_POINT_UNIX: &str = "-e";
pub const LINKER_MAIN_SYMBOL: &str = "main";
pub const LINKER_OUTPUT_UNIX: &str = "-o";

pub const STDLIB_SOURCE_PREFIX: &str = "std/";

// ============================================================================
// LLVM Target
// ============================================================================

pub const GENERIC_CPU: &str = "generic";
