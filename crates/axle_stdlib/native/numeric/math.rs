//! `std/math` — Phase 1 migration complete (modulo factory ctor).
//!
//! Constants, abs / min / max, sign / classification, transcendentals,
//! AND the `Math.X(...)` facade methods are all pure Axle in
//! `axle/numeric/math.axle`. `absExactI32` throws
//! `ArithmeticException` directly, transcendentals delegate to libm
//! via inline `@link_name` bindings, facade methods delegate to
//! same-file free fns.
//!
//! What's left here: the `Math` zero-arg factory ctor. User-side
//! sema synthesises a call to `mangle_method(module, "Math", "new")`
//! for every `Math.X(...)` lookup, which expects an
//! `__axle_stdlib_math_Math_new() -> i64` symbol. The Axle-declared
//! `constructor` lowers to a `Math::__ctor` symbol — close, but
//! lld won't match the two without an explicit `_new` shim. Until
//! the rename machinery picks up `::__ctor` → `_new` automatically
//! for ctor-less classes, the four-line factory below stays.

use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_math_Math_new() -> i64 {
    0
}
