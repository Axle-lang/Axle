# Numeric and time

Math helpers, random numbers, dates and durations — backed by
`std/numeric` and `std/time`.

## Math basics

```axle
use std::numeric::math;

let pi : f64 = math::pi();                       // 3.141592653589793
let e  : f64 = math::e();                        // 2.718281828459045

let s : f64 = math::sqrt(2.0);                   // 1.4142…
let p : f64 = math::pow(2.0, 10.0);              // 1024.0
let c : f64 = math::cbrt(27.0);                  // 3.0
let h : f64 = math::hypot(3.0, 4.0);             // 5.0
```

The full helper set (free functions in `std::numeric::math` or
methods on the `Math` class — both forms work) :

| Group | Functions |
|---|---|
| Constants | `pi`, `e`, `tau` |
| Absolute | `absI32`, `absI64`, `absF32`, `absF64` (+ `absExactI32` which throws on `INT_MIN`) |
| Min / Max | `minI32`, `maxI32`, `minI64`, `maxI64`, `minF64`, `maxF64` |
| Powers / roots | `pow`, `sqrt`, `cbrt`, `exp`, `hypot` |
| Logs | `ln`, `log2`, `log10` |
| Trig | `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2` |
| Hyperbolic | `sinh`, `cosh`, `tanh` |
| Rounding (→ `f64`) | `floor`, `ceil`, `trunc` |
| Rounding (→ `i64`) | `round`, `truncToInt`, `floorToInt`, `ceilToInt` |
| Sign / classify | `sign`, `isNaN`, `isInfinite`, `isFinite` |

### Calling style

Free function :

```axle
use std::numeric::math;
let r : f64 = math::sqrt(2.0);
```

Class method (the same function, reached through the auto-imported
`Math` facade) :

```axle
let r : f64 = Math.sqrt(2.0);
```

Both forms call the same routine — pick whichever reads better.

### Integer absolute value, two flavours

```axle
let a : i32 = math::absI32(-5);                  // 5 — wraps on INT_MIN
let b : i32 = math::absExactI32(-5);             // 5 — throws on INT_MIN
```

`absI32(INT_MIN)` returns `INT_MIN` (the two's-complement
edge case). `absExactI32` throws `ArithmeticException` instead —
use it when you can't tolerate silent overflow.

## NaN / Infinity handling

```axle
let x : f64 = 0.0 / 0.0;

if (math::isNaN(x)) {
    // NaN propagates through every arithmetic op
}
if (math::isInfinite(1.0 / 0.0)) { /* … */ }
```

NaN-aware code should always classify before comparing — `x == x`
is `false` for NaN, so the usual `==` operator can mislead.

### `sign(x)` is float-typed

```axle
let s : f64 = math::sign(-3.5);                  // -1.0
let z : f64 = math::sign(0.0);                   // 0.0
let n : f64 = math::sign(0.0 / 0.0);             // NaN
```

The float result lets you fold the sign into computations without
a branch.

## Random numbers

```axle
use std::numeric::random::Random;

fn main() : i32 {
    let r : Random = new Random();
    r.seed(42);                                  // deterministic

    let a : i32 = r.nextI32();                   // uniform i32
    let b : i64 = r.nextI64();
    let f : f64 = r.nextF64();                   // [0.0, 1.0)
    let p : boolean = r.nextBool();

    let dice : i32 = r.nextRangeI32(1, 7);       // [1, 7) — i.e. 1..6
    let big  : i64 = r.nextRangeI64(0, 1000000);

    return dice;
}
```

`Random` is **not** thread-safe — give each thread its own
`Random`. For deterministic tests, seed with a fixed value ; for
production, leave unseeded so the runtime mixes in the wall clock
and a process-specific salt.

### Picking a random list element

```axle
use std::collections::ArrayList;

fn pickRandom<T>(r : Random, items : ArrayList<T>) : T
    throws IndexOutOfBoundsException
{
    if (items.isEmpty()) {
        throw IndexOutOfBoundsException("pickRandom: empty list");
    }
    let i : i32 = r.nextRangeI32(0, items.size());
    return items.get(i);
}
```

## Time — wall clock

```axle
use std::system::System;

let nowMs : i64 = System.now();                   // Unix epoch milliseconds
let nowNs : i64 = System.nanoTime();              // monotonic nanoseconds — not wall-clock !
```

Use `System.now()` for "what's the date" and `System.nanoTime()`
for "how long did this take" — they're different counters with
different guarantees.

### Measuring elapsed time

```axle
fn timeIt() : i64 {
    let start : i64 = System.nanoTime();
    doWork();
    let end : i64 = System.nanoTime();
    return end - start;                           // nanoseconds elapsed
}
```

`nanoTime` is **monotonic** — never goes backward, immune to NTP
adjustments. Always use it for benchmarks.

## Dates — `LocalDateTime`

```axle
use std::time::datetime::LocalDateTime;

fn main() : i32 {
    let dt : LocalDateTime = LocalDateTime.now();
    let y  : i32 = dt.getYear();
    let m  : i32 = dt.getMonth();                 // 1..12
    let d  : i32 = dt.getDay();                   // 1..31
    let h  : i32 = dt.getHour();                  // 0..23

    return y;
}
```

### From a timestamp

```axle
let dt : LocalDateTime = LocalDateTime.fromMillis(1715342400000);
```

### Building explicitly

```axle
let dt : LocalDateTime = LocalDateTime.fromComponents(
    2026, 5, 10,                                  // year, month, day
    14, 23, 45,                                   // hour, minute, second
    0                                              // millisecond
);
```

### Formatting

```axle
use std::time::datetime;

let ms  : i64 = System.now();
let iso : string = datetime::formatIso8601(ms);   // "2026-05-10T14:23:45.123Z"
let d   : string = datetime::formatDate(ms);      // "2026-05-10"
let t   : string = datetime::formatTime(ms);      // "14:23:45"
let http: string = datetime::formatHttpDate(ms);  // "Sun, 10 May 2026 14:23:45 GMT"
```

### Parsing ISO-8601

```axle
fn parseTimestamp(s : string) : i64 throws ParseException {
    return datetime::parseIso8601(s);             // returns epoch millis
}
```

## Decomposing an epoch timestamp

```axle
use std::time::datetime;

let ms : i64 = 1715342400000;
let y  : i32 = datetime::yearOf(ms);
let m  : i32 = datetime::monthOf(ms);
let d  : i32 = datetime::dayOf(ms);
let dow: i32 = datetime::dayOfWeek(ms);           // 0 = Sunday … 6 = Saturday
```

For one-off field extraction, the free fns are cheaper than
constructing a `LocalDateTime`.

## Durations / sleep

```axle
use std::system::System;

fn rateLimited() : void {
    doWork();
    System.sleep(1000);                          // 1 second
}
```

`System.sleep(ms)` is millisecond-resolution. For sub-millisecond
delays use `nanoTime` busy-wait (rare ; usually a sign the
algorithm is wrong).

### Timeout pattern

```axle
fn pollUntil(deadlineMs : i64) : boolean {
    while (System.now() < deadlineMs) {
        if (check()) { return true; }
        System.sleep(50);
    }
    return false;
}

fn main() : i32 {
    let now : i64 = System.now();
    let ok  : boolean = pollUntil(now + 5000);   // 5-second deadline
    if (ok) { return 0; }
    return 1;
}
```

## Numeric conversions

```axle
let a : i32 = 42;
let b : i64 = a as i64;                          // widening — always safe
let c : f64 = a as f64;                          // i32 → f64 — exact for |a| < 2^53
let d : i32 = Math.truncToInt(3.9) as i32;       // 3 — truncate toward zero
let e : i32 = Math.truncToInt(-3.9) as i32;      // -3
```

`as` converts between integer widths and to `f64`, but **not** from a
float to an integer — that rounding decision must be explicit. Use
`Math.truncToInt` to truncate toward zero, or `Math.round` /
`Math.floorToInt` / `Math.ceilToInt` to round :

```axle
let t : i32 = Math.truncToInt(3.9) as i32;       // 3 — toward zero
let r : i64 = Math.round(3.5);                   // 4
let q : i64 = Math.round(2.5);                   // 2 (banker's rounding)
```

## Overflow semantics

| Type | Behaviour |
|---|---|
| `i32`, `i64` arithmetic | **wraps** silently on overflow (two's-complement) |
| `i64 / 0`, `i32 / 0` | throws `ArithmeticException` |
| `f64` arithmetic | follows IEEE-754 (`Infinity`, `NaN`) |
| `truncToInt(x)` for `x` outside `i64` range | saturates to the nearest representable `i64` |

```axle
let x : i32 = 2_147_483_647 + 1;                 // wraps to -2_147_483_648, no exception
```

If you need checked arithmetic, write the check yourself :

```axle
fn checkedAdd(a : i32, b : i32) : i32 throws ArithmeticException {
    let r : i32 = a + b;
    // Overflow iff signs of a and b match but differ from sign of r.
    if ((a > 0) == (b > 0) && (a > 0) != (r > 0)) {
        throw ArithmeticException("integer overflow");
    }
    return r;
}
```

## Patterns

### Clamping

```axle
fn clamp(x : f64, lo : f64, hi : f64) : f64 {
    return math::minF64(math::maxF64(x, lo), hi);
}

let v : f64 = clamp(input, 0.0, 1.0);
```

### Modulo handling negatives

```axle
// Axle `%` is "remainder" — keeps the sign of the dividend.
let r : i32 = (-7) % 3;                          // -1, not 2

// True modulo (always non-negative for positive divisor) :
fn modPos(a : i32, n : i32) : i32 {
    let r : i32 = a % n;
    if (r < 0) { return r + n; }
    return r;
}
```

### Linear interpolation

```axle
fn lerp(a : f64, b : f64, t : f64) : f64 {
    return a + (b - a) * t;
}
```

### Power-of-two rounding

```axle
fn nextPow2(n : i32) : i32 {
    let p : i32 = 1;
    while (p < n) { p = p * 2; }
    return p;
}
```

## See also

- [`std/numeric` reference](../stdlib/reference/numeric_math.md)
- [`std/numeric/random` reference](../stdlib/reference/numeric_random.md)
- [`std/time/datetime` reference](../stdlib/reference/time_datetime.md)
- [`std/system` reference](../stdlib/reference/system.md) — `now`, `sleep`, `nanoTime`
- [Concept index](../language/concept-index.md) — every numeric / time concept cross-linked
