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
    pub const PRINTF_0: &str = "axle_printf_0";     // format only
    pub const PRINTF_S: &str = "axle_printf_s";     // format + string
    pub const PRINTF_D: &str = "axle_printf_d";     // format + int
    pub const PRINTF_F: &str = "axle_printf_f";     // format + float

    // Axle runtime functions (may have different LLVM symbols for namespace)
    pub const EXIT: &str = "exit";
    pub const SLEEP: &str = "sleep";
    pub const NOW: &str = "now";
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
}

/// Resolver: Map from Axle function name to LLVM symbol name.
///
/// This mapping allows different Axle-visible names to resolve to different
/// LLVM symbols (e.g., "exit" → "__axle_exit" to avoid conflicts).
///
/// # Panics
/// Panics if the function name is not in the known set of Axle runtime functions.
pub fn resolve_symbol(axle_name: &str) -> &'static str {
    match axle_name {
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
        _ => panic!("Unknown runtime function: {}", axle_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_standard_c_functions_resolve() {
        assert_eq!(resolve_symbol(fn_name::MALLOC), symbol::MALLOC);
        assert_eq!(resolve_symbol(fn_name::FREE), symbol::FREE);
        assert_eq!(resolve_symbol(fn_name::MEMCPY), symbol::MEMCPY);
        assert_eq!(resolve_symbol(fn_name::MEMSET), symbol::MEMSET);
    }

    #[test]
    fn test_axle_runtime_functions_prefixed() {
        assert_eq!(resolve_symbol(fn_name::EXIT), "__axle_exit");
        assert_eq!(resolve_symbol(fn_name::SLEEP), "__axle_sleep");
        assert_eq!(resolve_symbol(fn_name::NOW), "__axle_now");
    }

    #[test]
    fn test_printf_variants_resolve() {
        assert_eq!(resolve_symbol(fn_name::PRINTF_0), symbol::PRINTF_0);
        assert_eq!(resolve_symbol(fn_name::PRINTF_S), symbol::PRINTF_S);
        assert_eq!(resolve_symbol(fn_name::PRINTF_D), symbol::PRINTF_D);
        assert_eq!(resolve_symbol(fn_name::PRINTF_F), symbol::PRINTF_F);
    }
}
