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

/// `%b` — `axle_printf_d` again, for the same reason: a `bool` crosses as the
/// `i32` its `i1` widens to, and the directive is what says to render
/// `true` / `false` rather than that `1` / `0`.
pub const PRINTF_B_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%b",
    symbol: fn_name::PRINTF_D,
};

// ─── stderr twins — `eprint(...)` / `eprintln(...)` ─────────────────────
//
// Same format strings as the stdout family above; only the runtime symbol
// differs (`axle_eprintf_*`, writing to stderr). Kept as a parallel table
// rather than a stream flag on `PrintfSpec` so `coerce_print_arg`'s
// exhaustive `HirType` match — the part that actually decides which spec a
// value needs — is written once and shared by both streams (see
// `builtins::print::stream::PrintStream::spec_for`).

/// `%d` — printed by `axle_eprintf_d(fmt, i32)`.
pub const EPRINTF_D_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%d",
    symbol: fn_name::EPRINTF_D,
};

/// `%ld` — printed by `axle_eprintf_ld(fmt, i64)`.
pub const EPRINTF_LD_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%ld",
    symbol: fn_name::EPRINTF_LD,
};

/// `%lu` — printed by `axle_eprintf_lu(fmt, u64)`.
pub const EPRINTF_LU_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%lu",
    symbol: fn_name::EPRINTF_LU,
};

/// `%f` — printed by `axle_eprintf_f(fmt, f64)`.
pub const EPRINTF_F_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%f",
    symbol: fn_name::EPRINTF_F,
};

/// `%s` — printed by `axle_eprintf_s(fmt, *const i8)`.
pub const EPRINTF_S_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%s",
    symbol: fn_name::EPRINTF_S,
};

/// `%c` — reuses `axle_eprintf_d`, mirroring [`PRINTF_CHAR_SPEC`].
pub const EPRINTF_CHAR_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%c",
    symbol: fn_name::EPRINTF_D,
};

/// `%b` — reuses `axle_eprintf_d`, mirroring [`PRINTF_B_SPEC`].
pub const EPRINTF_B_SPEC: PrintfSpec = PrintfSpec {
    fmt: "%b",
    symbol: fn_name::EPRINTF_D,
};
