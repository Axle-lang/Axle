//! `print(...)` / `println(...)` lowering — typed `axle_printf_*` /
//! `axle_eprintf_*` wrappers from the runtime staticlib
//! (`axle_runtime::printf`).
//!
//! One call per argument; for `println` the newline rides in the last
//! argument's format string, and only a zero-argument `println()` emits a
//! standalone `axle_printf_0("\n")`. The typed wrappers (sext to i32, fpext to
//! f64, ptrtoint to i64) keep the variadic boundary well-defined and sidestep
//! a direct `printf` / ucrt dependency.
//!
//! - [`lower`] — the per-call loop and the per-argument emission.
//! - [`stream`] — which stream a call writes to and the line ending.
//! - [`entries`] — the four dispatcher entries that fix those two.
//! - [`coerce`] — the per-rendering format spec and ABI coercion.

mod coerce;
pub(super) mod entries;
mod lower;
mod stream;

pub(super) use lower::lower_print;
pub(super) use stream::{LineEnding, PrintStream};
