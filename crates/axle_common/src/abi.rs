//! Axle Runtime ABI — Centralized function symbols and names.
//!
//! Defines all function names and LLVM symbols used in the Axle runtime,
//! ensuring consistency between:
//! - Axle-visible names (map keys in codegen)
//! - LLVM symbol names (what the linker resolves)
//! - C runtime implementations (in axle_runtime and standard C library)

/// Axle-visible function names (used as HashMap keys in code generation).
pub mod fn_name {
    // Standard C library functions
    pub const MALLOC: &str = "malloc";
    pub const FREE: &str = "free";
    pub const MEMCPY: &str = "memcpy";
    pub const MEMSET: &str = "memset";

    // Axle printf variants (format string + typed arguments)
    pub const PRINTF_0: &str = "axle_printf_0"; // format only
    pub const PRINTF_S: &str = "axle_printf_s"; // format + string
    pub const PRINTF_D: &str = "axle_printf_d"; // format + int
    pub const PRINTF_F: &str = "axle_printf_f"; // format + float

    // I/O functions
    pub const PRINT: &str = "print";
    pub const PRINTLN: &str = "println";

    // Axle runtime functions (may have different LLVM symbols for namespace)
    pub const EXIT: &str = "exit";
    pub const SLEEP: &str = "sleep";
    pub const NOW: &str = "now";

    // Concurrency functions
    pub const SPAWN: &str = "spawn";
    pub const FUTURE_GET: &str = "future_get";

    // Exception functions
    pub const THROW: &str = "throw";

    // String functions
    pub const STRING_CONCAT: &str = "axle_string_concat";
    pub const I64_TO_STRING: &str = "axle_i64_to_string";
    pub const F64_TO_STRING: &str = "axle_f64_to_string";
    pub const BOOL_TO_STRING: &str = "axle_bool_to_string";
    pub const CHAR_TO_STRING: &str = "axle_char_to_string";

    // Memory/ownership functions
    pub const ARENA_ALLOCATE: &str = "arena_allocate";
    pub const ARENA_RESET: &str = "arena_reset";
    pub const REFCOUNT_INCREMENT: &str = "refcount_increment";
    pub const REFCOUNT_DECREMENT: &str = "refcount_decrement";
}

/// LLVM symbol names (what the linker resolves to C implementations).
///
/// Standard C functions use their standard names (malloc, free, etc.).
/// Axle-specific functions are prefixed with `__axle_` to avoid collisions.
pub mod symbol {
    // Standard C library symbols (use standard names)
    pub const MALLOC: &str = "malloc";
    pub const FREE: &str = "free";
    pub const MEMCPY: &str = "memcpy";
    pub const MEMSET: &str = "memset";

    // Axle printf variants (also standard names, just typed versions)
    pub const PRINTF_0: &str = "axle_printf_0";
    pub const PRINTF_S: &str = "axle_printf_s";
    pub const PRINTF_D: &str = "axle_printf_d";
    pub const PRINTF_F: &str = "axle_printf_f";

    // Axle runtime functions (prefixed with __axle_ to avoid collisions)
    pub const EXIT: &str = "__axle_exit";
    pub const SLEEP: &str = "__axle_sleep";
    pub const NOW: &str = "__axle_now";

    // Concurrency functions
    pub const SPAWN: &str = "__axle_spawn";
    pub const FUTURE_GET: &str = "__axle_future_get";

    // Exception functions
    pub const THROW: &str = "__axle_throw";

    // String functions
    pub const STRING_CONCAT: &str = "axle_string_concat";
    pub const I64_TO_STRING: &str = "axle_i64_to_string";
    pub const F64_TO_STRING: &str = "axle_f64_to_string";
    pub const BOOL_TO_STRING: &str = "axle_bool_to_string";
    pub const CHAR_TO_STRING: &str = "axle_char_to_string";

    // Memory/ownership functions
    pub const ARENA_ALLOCATE: &str = "axle_arena_allocate";
    pub const ARENA_RESET: &str = "axle_arena_reset";
    pub const REFCOUNT_INCREMENT: &str = "axle_refcount_increment";
    pub const REFCOUNT_DECREMENT: &str = "axle_refcount_decrement";
}

/// Resolver: Map from Axle function name to LLVM symbol name.
///
/// This mapping allows different Axle-visible names to resolve to different
/// LLVM symbols (e.g., "exit" → "__axle_exit" to avoid conflicts).
///
/// # Panics
/// Panics if the function name is not in the known set of Axle runtime functions.
/// Resolve an Axle function name to its LLVM symbol name.
///
/// Returns None if the function is not a known runtime function.
pub fn resolve_symbol(axle_name: &str) -> Option<&'static str> {
    Some(match axle_name {
        fn_name::MALLOC => symbol::MALLOC,
        fn_name::FREE => symbol::FREE,
        fn_name::MEMCPY => symbol::MEMCPY,
        fn_name::MEMSET => symbol::MEMSET,
        fn_name::PRINTF_0 => symbol::PRINTF_0,
        fn_name::PRINTF_S => symbol::PRINTF_S,
        fn_name::PRINTF_D => symbol::PRINTF_D,
        fn_name::PRINTF_F => symbol::PRINTF_F,
        fn_name::EXIT => symbol::EXIT,
        fn_name::SLEEP => symbol::SLEEP,
        fn_name::NOW => symbol::NOW,
        fn_name::SPAWN => symbol::SPAWN,
        fn_name::FUTURE_GET => symbol::FUTURE_GET,
        fn_name::THROW => symbol::THROW,
        fn_name::STRING_CONCAT => symbol::STRING_CONCAT,
        fn_name::I64_TO_STRING => symbol::I64_TO_STRING,
        fn_name::F64_TO_STRING => symbol::F64_TO_STRING,
        fn_name::BOOL_TO_STRING => symbol::BOOL_TO_STRING,
        fn_name::CHAR_TO_STRING => symbol::CHAR_TO_STRING,
        fn_name::ARENA_ALLOCATE => symbol::ARENA_ALLOCATE,
        fn_name::ARENA_RESET => symbol::ARENA_RESET,
        fn_name::REFCOUNT_INCREMENT => symbol::REFCOUNT_INCREMENT,
        fn_name::REFCOUNT_DECREMENT => symbol::REFCOUNT_DECREMENT,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_standard_c_functions_resolve() {
        assert_eq!(resolve_symbol(fn_name::MALLOC), Some(symbol::MALLOC));
        assert_eq!(resolve_symbol(fn_name::FREE), Some(symbol::FREE));
        assert_eq!(resolve_symbol(fn_name::MEMCPY), Some(symbol::MEMCPY));
        assert_eq!(resolve_symbol(fn_name::MEMSET), Some(symbol::MEMSET));
    }

    #[test]
    fn test_axle_runtime_functions_prefixed() {
        assert_eq!(resolve_symbol(fn_name::EXIT), Some("__axle_exit"));
        assert_eq!(resolve_symbol(fn_name::SLEEP), Some("__axle_sleep"));
        assert_eq!(resolve_symbol(fn_name::NOW), Some("__axle_now"));
    }

    #[test]
    fn test_printf_variants_resolve() {
        assert_eq!(resolve_symbol(fn_name::PRINTF_0), Some(symbol::PRINTF_0));
        assert_eq!(resolve_symbol(fn_name::PRINTF_S), Some(symbol::PRINTF_S));
        assert_eq!(resolve_symbol(fn_name::PRINTF_D), Some(symbol::PRINTF_D));
        assert_eq!(resolve_symbol(fn_name::PRINTF_F), Some(symbol::PRINTF_F));
    }
}
