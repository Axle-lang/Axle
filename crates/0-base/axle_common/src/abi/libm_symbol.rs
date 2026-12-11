//! Faithful libm C-symbol names — the `@link` symbols of the
//! single-`f64` IEEE-754 operations that map 1:1 onto an LLVM
//! intrinsic.
//!
//! These are the bare libm symbols a stdlib `extern "C" fn` in
//! `std/ffi/libm` binds via `@link(symbol = "sqrt")`.
//!
//! They are the single source of truth for the libm-symbol → `@llvm.<op>.f64`
//! whitelist consumed by [`axle_hir_core::tables::intrinsics::IntrinsicLowering::for_symbol`]: sema
//! reads them to stamp the direct-intrinsic lowering, so the set of symbols
//! that bypass the `call @<sym>` libm path is defined in one place rather than
//! re-spelled as string literals at the stamp site.
//!
//! Two families live here, told apart by what the compiler does with them:
//!
//! - The faithful, single-argument rounding / sign / root operations
//!   ([`SQRT`] … [`TRUNC`], and the single-precision [`FLOORF`] / [`CEILF`])
//!   lower to an `@llvm.*` intrinsic.
//! - The transcendentals and the other two-argument operations
//!   ([`ERRNO_ONLY`]) keep the libm call: their `@llvm.*` forms still lower to
//!   a libm call and carry a distinct precision contract, so redirecting buys
//!   nothing. What the compiler changes for them is the declaration's memory
//!   effect, not the call.

/// `sqrt(x)` — IEEE square root → `@llvm.sqrt.f64`.
pub const SQRT: &str = "sqrt";
/// `fabs(x)` — IEEE magnitude → `@llvm.fabs.f64`.
pub const FABS: &str = "fabs";
/// `floor(x)` — round toward `-inf` → `@llvm.floor.f64`.
pub const FLOOR: &str = "floor";
/// `ceil(x)` — round toward `+inf` → `@llvm.ceil.f64`.
pub const CEIL: &str = "ceil";
/// `trunc(x)` — round toward zero → `@llvm.trunc.f64`.
pub const TRUNC: &str = "trunc";
/// `floorf(x)` — single-precision `floor` → `@llvm.floor.f32`, so an `f32`
/// rounds without widening to `f64` and narrowing back.
pub const FLOORF: &str = "floorf";
/// `ceilf(x)` — single-precision `ceil` → `@llvm.ceil.f32`.
pub const CEILF: &str = "ceilf";
/// `sinf(x)` — single-precision sine; the runtime carries it over vectors too.
pub const SINF: &str = "sinf";
/// `cosf(x)` — single-precision cosine; the runtime carries it over vectors too.
pub const COSF: &str = "cosf";

/// The libm operations whose only side effect is a write to `errno`.
///
/// Each is a pure function of its arguments except for the `errno` a domain or
/// range error sets. Both widths are listed: the `f`-suffixed symbol is the
/// single-precision routine an `f32` method binds, so that a sine of an `f32`
/// is not computed in double precision and narrowed.
///
/// Axle exposes no `errno` and no Axle-compiled code reads it; the runtime
/// reads it only inside the function that made the failing system call, never
/// across a math call. A declaration for one of these therefore claims no
/// memory effect, which is what lets LLVM merge two calls on the same operands
/// and hoist one out of a loop.
///
/// Not a lowering whitelist: none of these maps to an `@llvm.*` intrinsic.
pub const ERRNO_ONLY: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh", "exp", "log",
    "log2", "log10", "pow", "cbrt", "hypot", "round", "fmod", "sinf", "cosf", "tanf", "asinf",
    "acosf", "atanf", "sinhf", "coshf", "tanhf", "expf", "logf", "log2f", "log10f", "powf",
    "cbrtf", "roundf",
];

/// Whether a declaration of `symbol` may claim no memory effect: one of the
/// intrinsic-lowered operations, or one of [`ERRNO_ONLY`].
pub fn claims_no_memory_effect(symbol: &str) -> bool {
    matches!(symbol, SQRT | FABS | FLOOR | CEIL | TRUNC | FLOORF | CEILF)
        || ERRNO_ONLY.contains(&symbol)
}
