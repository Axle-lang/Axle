# `std/time` + `std/time/datetime`

## `std/time`

i64 millis arithmetic, saturating at the i64 bounds. Pure Axle, no native
pair: the saturation is tested before each `+` / `-` / `*`, because Axle's own
operators wrap, and the two clocks call `std/sys::now` / `nanoTime`. Guard:
`compile_pass/stdlib/time/time_saturates_at_i64_bounds.axle`.

| fn | sig |
|---|---|
| `instantNow()` | `() : i64` |
| `instantPlusMillis(t, ms)` / `instantMinusMillis(t, ms)` | `(i64, i64) : i64` |
| `instantUntil(start, end)` | `(i64, i64) : i64` |
| `durationFromSeconds(s)` / `durationToSeconds(ms)` | `(i64) : i64` |
| `durationFromMinutes(m)` / `durationToMinutes(ms)` | `(i64) : i64` |
| `durationFromHours(h)` / `durationToHours(ms)` | `(i64) : i64` |
| `monotonicNanos()` | `() : i64` |

> ❌ Missing: `class Instant`, `class Duration` (still free fns).

## `std/time/datetime`

UTC calendar formatting + parsing (Howard Hinnant's proleptic Gregorian
algorithms). Pure Axle, no native pair. Two things carry it:
- **Floor division.** `__dtFloorDiv` / `__dtFloorMod` exist because Axle's `/`
  and `%` truncate toward zero, which would put an instant before the epoch on
  the wrong day.
- **Shared renderers.** The `__dtFormat*` renderers serve both the free fns and
  `LocalDateTime`. A method named like a free fn cannot reach that fn by its
  bare name, so both call the renderer.

`parseIso8601` reads digits byte by byte. It refuses a signed field and any
text after the optional `Z`. Guard:
`compile_pass/stdlib/time/datetime_calendar_edges.axle`.

### Free functions

| fn | sig | throws |
|---|---|---|
| `formatIso8601(millis)` | `(i64) : string` | — |
| `formatDate(millis)` / `formatTime(millis)` | `(i64) : string` | — |
| `formatHttpDate(millis)` (RFC 7231) | `(i64) : string` | — |
| `yearOf` / `monthOf` / `dayOf` / `hourOf` / `minuteOf` / `secondOf` / `millisecondOf` / `dayOfWeek` | `(i64) : i32` | — |
| `buildEpochMillis(year, month, day, hour, minute, second, millis)` | `(i32 × 7) : i64` | — |
| `parseIso8601(s)` | `(string) : i64` | `ParseException` |

### `class LocalDateTime`

A heap class holding one `millis : i64`; every `plus*` returns a new instance.

| Method | Signature |
|---|---|
| `constructor(millis)` | `(i64)` |
| `static now()` / `static fromMillis(millis)` | `() : LocalDateTime` / `(i64) : LocalDateTime` |
| `static fromComponents(year, month, day, hour, minute, second)` | `(i32 × 6) : LocalDateTime` |
| `getYear` / `getMonth` / `getDay` / `getHour` / `getMinute` / `getSecond` | `() : i32` |
| `toMillis` | `() : i64` |
| `plusDays(days)` / `plusHours(hours)` / `plusMinutes(minutes)` / `plusSeconds(seconds)` | `(i32) : LocalDateTime` |
| `formatIso` / `formatDate` | `() : string` |

> ❌ Missing: `ZonedDateTime`.

## See also

- [`README.md`](README.md) — the stdlib surface index this module belongs to
- [`sys.md`](sys.md) — the two clocks underneath: `std/time` saturates what
  `std/sys` reads, and nothing here caches it
- [`text.md`](text.md) — `formatIso` / `formatDate` build on the string surface
