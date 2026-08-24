//! FFI symbol names for the numeric primitive-receiver method surface
//! (`x.sqrt()`, `n.abs()`, `a.min(b)`, `f.floor()`).
//!
//! The stdlib declares each as a top-level `__`-prefixed free function —
//! `axle/numeric/math.axle` for most of them, `axle/numeric/ieee.axle` for the
//! three classification predicates, `axle/text/boxing.axle` for the radix
//! renderers and `axle/text/text.axle` for the string parsers. Sema's
//! `expr::dispatch::calls::primitives` maps the Axle method name to the symbol
//! through these constants and lowers the call with the receiver as argument 0.
//!
//! **The constants are Axle names, not mangled symbols.** `lower_to_free_fn`
//! resolves one through `ctx.naming.ids.lookup_function`, and
//! `stdlib_class::free_function::synthesize` finds the declaring module by
//! walking every module for a function of that name — so moving a declaration
//! between stdlib modules moves the FFI mangling
//! (`__axle_stdlib_<stem>_<name>`) on both sides at once and is invisible here.
//!
//! **Why a free function and not a class member.** The primitive path resolves
//! its target through `stdlib_class::free_function::synthesize`, which refuses
//! a qualified key (`Class.method`) by construction — a class member is reached
//! by the class path. So each entry names a real top-level function, exactly as
//! the string surface's `__stringLength` does.
//!
//! **Why `__`.** The prefix is what keeps the symbol out of the user
//! namespace: a program writing `sqrt(x)` gets `E0002 Undefined function`,
//! because the name genuinely does not exist there — nothing is masked.

use crate::declare_stdlib_symbols;

declare_stdlib_symbols! {
    // ── f64: roots, powers, transcendentals ─────────────────────
    /// `x.sqrt()` — delegates to libm.
    F64_SQRT = "__f64Sqrt",
    /// `x.pow(e)` — delegates to libm.
    F64_POW = "__f64Pow",

    // ── f64: rounding ───────────────────────────────────────────
    /// `x.floor()` — the largest integral `f64` not above `x`.
    F64_FLOOR = "__f64Floor",
    /// `x.ceil()` — the smallest integral `f64` not below `x`.
    F64_CEIL = "__f64Ceil",
    /// `x.trunc()` — the integral part, toward zero.
    F64_TRUNC = "__f64Trunc",
    /// `x.round()` — half away from zero, narrowed to `i64`.
    F64_ROUND = "__f64Round",

    // ── f64: magnitude and ordering ─────────────────────────────
    /// `x.abs()`.
    F64_ABS = "__f64Abs",
    /// `a.min(b)` — answers `b` when either side is a NaN, the comparison
    /// being false in both directions.
    F64_MIN = "__f64Min",
    /// `a.max(b)`.
    F64_MAX = "__f64Max",

    // ── f64: classification ─────────────────────────────────────
    /// `x.isNaN()` — exponent saturated, mantissa not zero.
    F64_IS_NAN = "__f64IsNaN",
    /// `x.isFinite()` — neither NaN nor an infinity.
    F64_IS_FINITE = "__f64IsFinite",
    /// `x.isInfinite()` — exponent saturated, mantissa zero, either sign.
    F64_IS_INFINITE = "__f64IsInfinite",

    // ── i32 / i64: magnitude and ordering ───────────────────────
    /// `n.abs()` — wraps on the type's minimum, whose negation overflows.
    I32_ABS = "__i32Abs",
    I32_MIN_OF = "__i32Min",
    I32_MAX_OF = "__i32Max",
    /// `n.abs()` — wraps on the type's minimum, whose negation overflows.
    I64_ABS = "__i64Abs",
    I64_MIN_OF = "__i64Min",
    I64_MAX_OF = "__i64Max",
    /// `n.absChecked()` — throws `ArithmeticException` on the type's minimum
    /// instead of wrapping, unlike the plain `abs()` above.
    I32_ABS_CHECKED = "__i32AbsChecked",
    I64_ABS_CHECKED = "__i64AbsChecked",

    // ── f64: cube root and remaining transcendentals ────────────
    /// `x.cbrt()` — real cube root, defined for every real (negatives
    /// included), unlike `sqrt`.
    F64_CBRT = "__f64Cbrt",
    /// `x.exp()` — `e` raised to `x`.
    F64_EXP = "__f64Exp",
    /// `x.ln()` — natural logarithm; `NaN` below zero, `-inf` at zero.
    F64_LN = "__f64Ln",
    /// `x.log2()`.
    F64_LOG2 = "__f64Log2",
    /// `x.log10()`.
    F64_LOG10 = "__f64Log10",

    // ── f64: trigonometric and hyperbolic ────────────────────────
    F64_SIN = "__f64Sin",
    F64_COS = "__f64Cos",
    F64_TAN = "__f64Tan",
    F64_ASIN = "__f64Asin",
    F64_ACOS = "__f64Acos",
    F64_ATAN = "__f64Atan",
    F64_SINH = "__f64Sinh",
    F64_COSH = "__f64Cosh",
    F64_TANH = "__f64Tanh",

    // ── f64: sign and the sanctioned float→int conversions ──────
    /// `x.sign()` — `-1.0` / `0.0` / `1.0`, `NaN` passed through.
    F64_SIGN = "__f64Sign",
    /// `x.truncToInt()` — toward zero, saturating, via `as i64`.
    F64_TRUNC_TO_INT = "__f64TruncToInt",
    /// `x.floorToInt()` — toward `-inf`.
    F64_FLOOR_TO_INT = "__f64FloorToInt",
    /// `x.ceilToInt()` — toward `+inf`.
    F64_CEIL_TO_INT = "__f64CeilToInt",

    // ── i32 / i64: radix rendering ───────────────────────────────
    // Implemented in `text/boxing.axle`, where the shared `__formatHex` /
    // `__formatBinary` / `__formatOctal` scratch-buffer writers live; the
    // symbols are declared here alongside the rest of the numeric-receiver
    // surface, exactly as `STRING_TO_I32` below names a `text.axle` function.
    /// `v.toHex()` — lowercase, no leading zeros, unsigned interpretation.
    I32_TO_HEX = "__i32ToHex",
    /// `v.toBin()` — no leading zeros, no `0b`, unsigned interpretation.
    I32_TO_BIN = "__i32ToBin",
    /// `v.toOct()` — no leading zeros, unsigned interpretation.
    I32_TO_OCT = "__i32ToOct",
    I64_TO_HEX = "__i64ToHex",
    I64_TO_BIN = "__i64ToBin",

    // ── string → number ─────────────────────────────────────────
    /// `s.toI32()` — throws `ParseException` on a string that is not one.
    STRING_TO_I32 = "__stringToI32",
    STRING_TO_I64 = "__stringToI64",
    STRING_TO_F64 = "__stringToF64",
    STRING_TO_BOOL = "__stringToBool",
}
