//! FFI symbol names for the numeric primitive-receiver method surface
//! (`x.sqrt()`, `n.abs()`, `a.min(b)`, `f.floor()`).
//!
//! `axle/numeric/math.axle` declares each as a top-level `__`-prefixed free
//! function; sema's `expr::dispatch::calls::primitives` maps the Axle method
//! name to the symbol through these constants, and lowers the call with the
//! receiver as argument 0.
//!
//! **Why a free function and not `Math::sqrt`.** The primitive path resolves
//! its target through `stdlib_class::synthesize`, which refuses a qualified
//! key (`Math.sqrt`) by construction — a class member is reached by the class
//! path. So each entry names a real top-level function, exactly as the string
//! surface's `__stringLength` does. The `Math::` statics delegate to these,
//! rather than the reverse, so the implementation exists once.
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
    /// `a.min(b)` — NaN-propagating like the `Math` façade it backs.
    F64_MIN = "__f64Min",
    /// `a.max(b)`.
    F64_MAX = "__f64Max",

    // ── f64: classification ─────────────────────────────────────
    /// `x.isNaN()` — the one comparison a NaN fails against itself.
    F64_IS_NAN = "__f64IsNaN",
    /// `x.isFinite()` — neither NaN nor an infinity.
    F64_IS_FINITE = "__f64IsFinite",
    /// `x.isInfinite()` — an infinity, NaN excluded first.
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

    // ── string → number ─────────────────────────────────────────
    /// `s.toI32()` — throws `ParseException` on a string that is not one.
    STRING_TO_I32 = "__stringToI32",
    STRING_TO_I64 = "__stringToI64",
    STRING_TO_F64 = "__stringToF64",
    STRING_TO_BOOL = "__stringToBool",
}
