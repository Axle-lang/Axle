//! Faithful libm C-symbol names — the `@link(symbol = …)` values for the
//! single-`f64` IEEE-754 operations that map 1:1 onto an LLVM
//! intrinsic.
//!
//! These are the bare libm symbols a stdlib `extern "C" fn` in
//! `std/ffi/libm` binds via `@link(symbol = "sqrt")`. They are the single
//! source of truth for the libm-symbol → `@llvm.<op>.f64` whitelist
//! consumed by [`axle_hir::IntrinsicLowering::for_link_name`]: sema
//! reads them to stamp the direct-intrinsic lowering, so the set of
//! symbols that bypass the `call @<sym>` libm path is defined in one
//! place rather than re-spelled as string literals at the stamp site.
//!
//! Only the faithful, single-argument rounding / sign / root
//! operations live here. Transcendentals (`sin` / `exp` / `pow` / …)
//! are intentionally absent — their `@llvm.*` forms still lower to a
//! libm call and carry distinct errno / precision contracts, so there
//! is no win and a real risk of semantic drift.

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
