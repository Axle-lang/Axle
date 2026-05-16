# `std/time` + `std/time/datetime`

## `std/time`

i64 millis arithmetic, saturating.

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

UTC calendar formatting + parsing (Howard Hinnant).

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

| Method | Signature |
|---|---|
| `now()` / `fromMillis(millis)` | `() : LocalDateTime` / `(i64) : LocalDateTime` |
| `fromComponents(year, month, day, hour, minute, second)` | `(i32 × 6) : LocalDateTime` |
| `getYear` / `getMonth` / `getDay` / `getHour` / `getMinute` / `getSecond` | `() : i32` |
| `toMillis` | `() : i64` |
| `plusDays(days)` / `plusHours(hours)` / `plusMinutes(minutes)` / `plusSeconds(seconds)` | `(i32) : LocalDateTime` |
| `formatIso` / `formatDate` | `() : string` |

> ❌ Missing: `ZonedDateTime`.
