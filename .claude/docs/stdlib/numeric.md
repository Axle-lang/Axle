# `std/numeric/*`

## `std/numeric/math`

IEEE-754; a pure static-utility class. There are **no module-level free
functions** — every operation is a `static fn` on `class Math`, called as
`Math::sqrt(x)`, `Math::pi()`, … Constants are zero-arg static methods.
Pure Axle: constants and pure-arithmetic helpers have Axle bodies,
transcendentals delegate to libm through the shared `std/ffi/libm`
binding module (`use std::ffi::libm;` — no inline externs),
`absCheckedI32` / `absCheckedI64` throw `ArithmeticException` directly.

### `class Math` static methods

| static method | sig |
|---|---|
| `pi` / `e` / `tau` | `() : f64` |
| `absI32` / `absI64` | `(i32) : i32` / `(i64) : i64` |
| `absCheckedI32` / `absCheckedI64` (overflow-strict; raise on `MIN`) | `(i32) : i32` / `(i64) : i64` |
| `absF32` / `absF64` | `(f32) : f32` / `(f64) : f64` |
| `minI32` / `maxI32` | `(i32, i32) : i32` |
| `minI64` / `maxI64` | `(i64, i64) : i64` |
| `minF64` / `maxF64` | `(f64, f64) : f64` |
| `pow` | `(base : f64, exp : f64) : f64` |
| `sqrt` / `cbrt` | `(f64) : f64` |
| `exp` (`e^x`) | `(f64) : f64` |
| `ln` / `log2` / `log10` | `(f64) : f64` |
| `hypot` | `(f64, f64) : f64` |
| `sin` / `cos` / `tan` / `asin` / `acos` / `atan` (radians) | `(f64) : f64` |
| `atan2` | `(y, x) : f64` |
| `sinCos` (returns `(sin x, cos x)`) | `(f64) : (f64, f64)` |
| `sinh` / `cosh` / `tanh` | `(f64) : f64` |
| `floor` / `ceil` / `trunc` | `(f64) : f64` |
| `truncToInt` / `floorToInt` / `ceilToInt` | `(f64) : i64` |
| `round` | `(f64) : i64` |
| `sign` | `(f64) : f64` |
| `isNaN` / `isInfinite` / `isFinite` | `(f64) : bool` |

Math holds no state, allocates nothing, and (apart from the two
`absChecked*` methods) throws nothing — failing operations follow IEEE
754 and return `NaN` / `±∞`. Unlike `Random` below, Math is **not** a
facade over a set of free functions: there is no free-function layer to
delegate to, so the watchdog `tools/watchdogs/check_facade_delegates.sh` (which
fires only when a static facade re-declares a `extern "C" fn` its module
already exposes as a free fn) is vacuously satisfied here.

## `std/numeric/random`

Process-wide xoshiro256** RNG; seeded from `nanoTime()` on first use.

### Free functions

| fn | sig |
|---|---|
| `seed(s)` | `(i64) : void` |
| `nextI32` / `nextI64` | `() : i32` / `() : i64` |
| `nextF64` (`[0.0, 1.0)`) | `() : f64` |
| `nextBool` | `() : bool` |
| `nextRangeI32(min, max)` / `nextRangeI64(min, max)` | `(i32, i32) : i32` / `(i64, i64) : i64` |

### `class Random` (static facade)

Same method names as the free fns; each method is a same-file pure-Axle delegation to the native free fn (`tools/watchdogs/check_facade_delegates.sh`), so every call routes through the single process-wide stream.
