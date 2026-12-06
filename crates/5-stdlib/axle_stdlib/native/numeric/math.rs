//! `std/math` — numeric math facade.
//!
//! Constants, abs / min / max, sign / classification, transcendentals,
//! AND the `Math.X(...)` facade methods are all pure Axle in
//! `axle/numeric/math.axle`. `absCheckedI32` / `absCheckedI64` throw
//! `ArithmeticException` directly, transcendentals delegate to libm
//! through the `std/ffi/libm` bindings, facade methods delegate to
//! same-file free fns.
//!
//! What's left here: the `Math` zero-arg factory. Sema calls
//! `mangle_method(module, "Math", "new")` for every `Math.X(...)`
//! lookup, so the symbol `__axle_stdlib_math_Math_new() -> i64` must
//! exist. Naming a class constructor `_new` is not derived from the
//! Axle-declared `constructor` (which lowers to `Math::__ctor`), so
//! this factory supplies the symbol sema asks for.

use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_math_Math_new() -> i64 {
    0
}
