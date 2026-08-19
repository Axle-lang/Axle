//! Printf format-string and runtime symbol pairs.
//!
//! Each variant of the Axle printf family
//! (`axle_printf_d`, `axle_printf_ld`, …) expects a specific
//! format specifier. Pairing the format strings with their
//! symbols here keeps the two halves from drifting under a
//! unilateral rename.

use super::fn_name;

/// Format-string + runtime symbol pair for one printf variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrintfSpec {
    /// C-style format string understood by the runtime.
    pub fmt: &'static str,
    /// Axle-visible symbol name (maps 1:1 to `symbol::PRINTF_*`).
    pub symbol: &'static str,
}

/// `%d` — printed by `axle_printf_d(fmt, i32)`.
pub const PRINTF_D_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%d",
    symbol: fn_name::PRINTF_D,
};

/// `%ld` — printed by `axle_printf_ld(fmt, i64)`.
pub const PRINTF_LD_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%ld",
    symbol: fn_name::PRINTF_LD,
};

/// `%lu` — printed by `axle_printf_lu(fmt, u64)`.
///
/// Distinct from [`PRINTF_LD_SPEC`] in the *runtime* half, not the codegen
/// half: both carry one 64-bit slot, and which one is chosen decides whether
/// the top half of `u64` renders as itself or as a negative number.
pub const PRINTF_LU_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%lu",
    symbol: fn_name::PRINTF_LU,
};

/// `%f` — printed by `axle_printf_f(fmt, f64)`.
pub const PRINTF_F_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%f",
    symbol: fn_name::PRINTF_F,
};

/// `%s` — printed by `axle_printf_s(fmt, *const i8)`.
pub const PRINTF_S_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%s",
    symbol: fn_name::PRINTF_S,
};

/// `%c` — reuses `axle_printf_d` (char is a 32-bit code point
/// widened to i32 by the caller).
pub const PRINTF_CHAR_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%c",
    symbol: fn_name::PRINTF_D,
};
