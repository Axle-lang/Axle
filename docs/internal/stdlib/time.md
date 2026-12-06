# `std/time` + `std/time/datetime`

**What it is.** Millisecond arithmetic and UTC calendar formatting. **Why it matters.** The arithmetic saturates at the bounds of `i64` rather than wrapping. **How to use it.** Use the instant and duration functions for arithmetic, and the datetime module for text and calendar fields.

```axle
use std::time;
use std::time::datetime;
use std::time::datetime::LocalDateTime;

fn stamp() : string ! ParseException {
    let start : i64 = time::instantNow();
    let end : i64 = time::instantPlusMillis(start, 1500);
    let took : i64 = time::instantUntil(start, end);   // 1500
    let when : LocalDateTime = LocalDateTime::fromMillis(end);
    return when.formatIso();
}
```

The page covers two modules. `std/time` is the millisecond arithmetic, over plain `i64` values. `std/time/datetime` turns an `i64` into calendar text and fields, and back.

```text
  std/time                    std/time/datetime
  ─────────                   ─────────────────
  instantNow ──► std/sys::now        formatIso8601 · formatDate · formatTime
  monotonicNanos ──► nanoTime        formatHttpDate
  +/- millis, saturating             yearOf … dayOfWeek ── buildEpochMillis
  durations ↔ seconds/min/hours      parseIso8601 (ParseException)
                                      LocalDateTime (immutable wrapper)
```

## `std/time`

`i64` millisecond arithmetic, saturating at the `i64` bounds. It is pure Axle, with no native pair. The saturation is tested before each `+`, `-` or `*`, because Axle's own operators wrap. The two clocks call `std/sys::now` and `nanoTime`. The guard for the behaviour is `compile_pass/stdlib/time/time_saturates_at_i64_bounds.axle`.

| fn | sig |
|---|---|
| `instantNow()` | `() : i64`, the wall clock in epoch milliseconds (from `now`) |
| `instantPlusMillis(t, ms)` / `instantMinusMillis(t, ms)` | `(i64, i64) : i64` |
| `instantUntil(start, end)` | `(i64, i64) : i64`, the difference in milliseconds |
| `durationFromSeconds(s)` / `durationToSeconds(ms)` | `(i64) : i64` |
| `durationFromMinutes(m)` / `durationToMinutes(ms)` | `(i64) : i64` |
| `durationFromHours(h)` / `durationToHours(ms)` | `(i64) : i64` |
| `monotonicNanos()` | `() : i64`, from `nanoTime`, not a wall clock |

`instantNow` and `monotonicNanos` are different clocks. Use `instantNow` for a timestamp that means something outside the process. Use `monotonicNanos` to measure an interval.

## `std/time/datetime`

UTC calendar formatting and parsing, using Howard Hinnant's proleptic Gregorian algorithms. It is pure Axle, with no native pair. Two pieces carry it:

- **Floor division.** `__dtFloorDiv` and `__dtFloorMod` exist because Axle's `/` and `%` truncate toward zero. Truncation would put an instant before the epoch on the wrong day.
- **Shared renderers.** The `__dtFormat*` renderers serve both the free functions and `LocalDateTime`. A method named like a free function cannot reach that function by its bare name, so both call the renderer.

`parseIso8601` reads the digits byte by byte. It refuses a signed field, and it refuses any text after the optional `Z`. A component outside its range is not refused: it carries into the next unit, so `2026-13-01` names January 2027 and `2026-02-31` names 3 March. It accepts a space in place of the `T` separator, and an optional fraction of the second — a decimal point must be followed by at least one digit. The guard is `compile_pass/stdlib/time/datetime_calendar_edges.axle`.

### Free functions

| fn | sig | throws |
|---|---|---|
| `formatIso8601(millis)` | `(i64) : string` | — |
| `formatDate(millis)` / `formatTime(millis)` | `(i64) : string` | — |
| `formatHttpDate(millis)` (RFC 7231) | `(i64) : string` | — |
| `yearOf` / `monthOf` / `dayOf` / `hourOf` / `minuteOf` / `secondOf` / `millisecondOf` / `dayOfWeek` | `(i64) : i32` | — |
| `buildEpochMillis(year, month, day, hour, minute, second, millis)` | `(i32, i32, i32, i32, i32, i32, i32) : i64` | — |
| `parseIso8601(s)` | `(string) : i64` | `ParseException` |

`buildEpochMillis` is the inverse of the field readers: it takes calendar fields and returns epoch milliseconds. Every product and sum saturates at the `i64` bounds, like the rest of the module.

```axle
use std::time::datetime;

fn fields() : i32 {
    let ms : i64 = datetime::buildEpochMillis(2024, 2, 29, 12, 0, 0, 0);
    return datetime::dayOf(ms);   // 29
}
```

### `class LocalDateTime`

A heap class holding one `millis : i64`. It is an immutable UTC instant with calendar accessors. Every `plus*` returns a fresh `LocalDateTime`, so a chain of calls never alters a receiver that someone else still holds, and each addition saturates at the `i64` millisecond bounds like the free arithmetic above.

| Method | Signature |
|---|---|
| `constructor(millis)` | `(i64)` |
| `static now()` / `static fromMillis(millis)` | `() : LocalDateTime` / `(i64) : LocalDateTime` |
| `static fromComponents(year, month, day, hour, minute, second)` | `(i32, i32, i32, i32, i32, i32) : LocalDateTime`, with zero milliseconds |
| `getYear` / `getMonth` / `getDay` / `getHour` / `getMinute` / `getSecond` | `() : i32` |
| `toMillis` | `() : i64` |
| `plusDays(days)` / `plusHours(hours)` / `plusMinutes(minutes)` / `plusSeconds(seconds)` | `(i32) : LocalDateTime` |
| `formatIso` / `formatDate` | `() : string` |

## See also

- [`README.md`](README.md): the stdlib surface index this module belongs to.
- [`sys.md`](sys.md): the two clocks underneath. `std/time` saturates the values `std/sys` reads, and nothing here caches them.
- [`text.md`](text.md): `formatIso` and `formatDate` build on the string surface.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `class Instant` and `class Duration` | Not provided. Instants and durations are free functions over `i64` milliseconds. | A class in `axle/time/` that wraps the same arithmetic. |
| `ZonedDateTime` | Not provided. Only UTC calendar values exist. | `axle/time/datetime`, with a time-zone source. |
