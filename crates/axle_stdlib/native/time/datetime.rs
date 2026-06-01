//! `std/datetime` — calendar-aware time formatting (UTC).
//!
//! Howard Hinnant's `civil_from_days` / `days_from_civil` for
//! Gregorian arithmetic. Pure-Rust, no `chrono` dep.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

const MS_PER_SEC: i64 = 1_000;
const MS_PER_MIN: i64 = 60 * MS_PER_SEC;
const MS_PER_HOUR: i64 = 60 * MS_PER_MIN;
const MS_PER_DAY: i64 = 24 * MS_PER_HOUR;

/// Convert days since epoch (1970-01-01) to (year, month, day).
/// Howard Hinnant, https://howardhinnant.github.io/date_algorithms.html
fn civil_from_days(z: i64) -> (i32, i32, i32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as i32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as i32;
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m, d)
}

fn days_from_civil(y: i32, m: i32, d: i32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) as u32 + 2) / 5 + d as u32 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

fn split(millis: i64) -> (i32, i32, i32, i32, i32, i32, i32) {
    // floor-divide semantics so negative epochs decompose correctly.
    let days = millis.div_euclid(MS_PER_DAY);
    let mut rem = millis.rem_euclid(MS_PER_DAY);
    let hour = (rem / MS_PER_HOUR) as i32;
    rem %= MS_PER_HOUR;
    let minute = (rem / MS_PER_MIN) as i32;
    rem %= MS_PER_MIN;
    let second = (rem / MS_PER_SEC) as i32;
    let ms = (rem % MS_PER_SEC) as i32;
    let (y, m, d) = civil_from_days(days);
    (y, m, d, hour, minute, second, ms)
}

#[axle_native]
fn __axle_stdlib_datetime_formatIso8601(millis: i64) -> AxleString {
    let (y, m, d, h, mi, s, ms) = split(millis);
    AxleString::from_rust(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y, m, d, h, mi, s, ms
    ))
}

#[axle_native]
fn __axle_stdlib_datetime_formatDate(millis: i64) -> AxleString {
    let (y, m, d, _, _, _, _) = split(millis);
    AxleString::from_rust(format!("{:04}-{:02}-{:02}", y, m, d))
}

#[axle_native]
fn __axle_stdlib_datetime_formatTime(millis: i64) -> AxleString {
    let (_, _, _, h, mi, s, _) = split(millis);
    AxleString::from_rust(format!("{:02}:{:02}:{:02}", h, mi, s))
}

const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTH_NAMES: [&str; 13] = [
    "", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn weekday_from_millis(millis: i64) -> i32 {
    // 1970-01-01 was a Thursday → day 0 = 4 (Thursday).
    let days = millis.div_euclid(MS_PER_DAY);
    ((days + 4).rem_euclid(7)) as i32
}

#[axle_native]
fn __axle_stdlib_datetime_formatHttpDate(millis: i64) -> AxleString {
    let (y, m, d, h, mi, s, _) = split(millis);
    let dow = weekday_from_millis(millis) as usize;
    AxleString::from_rust(format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
        DAY_NAMES[dow], d, MONTH_NAMES[m as usize], y, h, mi, s
    ))
}

#[axle_native]
fn __axle_stdlib_datetime_yearOf(millis: i64) -> i32 {
    split(millis).0
}

#[axle_native]
fn __axle_stdlib_datetime_monthOf(millis: i64) -> i32 {
    split(millis).1
}

#[axle_native]
fn __axle_stdlib_datetime_dayOf(millis: i64) -> i32 {
    split(millis).2
}

#[axle_native]
fn __axle_stdlib_datetime_hourOf(millis: i64) -> i32 {
    split(millis).3
}

#[axle_native]
fn __axle_stdlib_datetime_minuteOf(millis: i64) -> i32 {
    split(millis).4
}

#[axle_native]
fn __axle_stdlib_datetime_secondOf(millis: i64) -> i32 {
    split(millis).5
}

#[axle_native]
fn __axle_stdlib_datetime_millisecondOf(millis: i64) -> i32 {
    split(millis).6
}

#[axle_native]
fn __axle_stdlib_datetime_dayOfWeek(millis: i64) -> i32 {
    weekday_from_millis(millis)
}

#[axle_native]
fn __axle_stdlib_datetime_buildEpochMillis(
    year: i32,
    month: i32,
    day: i32,
    hour: i32,
    minute: i32,
    second: i32,
    millis: i32,
) -> i64 {
    let days = days_from_civil(year, month, day);
    days * MS_PER_DAY
        + hour as i64 * MS_PER_HOUR
        + minute as i64 * MS_PER_MIN
        + second as i64 * MS_PER_SEC
        + millis as i64
}

fn parse_int(s: &str) -> Option<i64> {
    s.parse::<i64>().ok()
}

fn parse_iso8601_inner(s: &str) -> Option<i64> {
    // Accept "YYYY-MM-DDTHH:MM:SS[.fff][Z]" with optional fraction.
    let bytes = s.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let y = parse_int(&s[0..4])? as i32;
    if bytes[4] != b'-' {
        return None;
    }
    let mo = parse_int(&s[5..7])? as i32;
    if bytes[7] != b'-' {
        return None;
    }
    let d = parse_int(&s[8..10])? as i32;
    if bytes[10] != b'T' && bytes[10] != b' ' {
        return None;
    }
    let h = parse_int(&s[11..13])? as i32;
    if bytes[13] != b':' {
        return None;
    }
    let mi = parse_int(&s[14..16])? as i32;
    if bytes[16] != b':' {
        return None;
    }
    let sec = parse_int(&s[17..19])? as i32;
    let mut ms = 0i32;
    let mut idx = 19;
    if idx < bytes.len() && bytes[idx] == b'.' {
        idx += 1;
        let start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        let frac = &s[start..idx];
        if !frac.is_empty() {
            // Take first 3 digits as millis; truncate the rest.
            let take = frac.len().min(3);
            let head = &frac[..take];
            let v: i64 = head.parse().ok()?;
            // Pad to millis.
            ms = match take {
                1 => (v * 100) as i32,
                2 => (v * 10) as i32,
                3 => v as i32,
                _ => 0,
            };
        }
    }
    if idx < bytes.len() && bytes[idx] != b'Z' {
        return None;
    }
    Some(__axle_stdlib_datetime_buildEpochMillis(
        y, mo, d, h, mi, sec, ms,
    ))
}

#[axle_native]
fn __axle_stdlib_datetime_parseIso8601(s: AxleString, _err: *mut AxleException) -> i64 {
    match parse_iso8601_inner(s.as_str()) {
        Some(v) => v,
        None => {
            // _err is unused — codegen omits the out-param; propagation
            // flows through AxleException::raise → axle_native_throw.
            AxleException::raise(
                exception_class_name::PARSE_EXCEPTION,
                &format!("parseIso8601({:?})", s.as_str()),
            );
            0
        }
    }
}

// --- LocalDateTime ----------------------------------------------------------
//
// Calendar wrapper around an `i64 millis-since-epoch`. Stored as
// the raw i64 in the handle registry (immutable per-instance);
// `plus*` returns a new handle so the API stays value-style.

use crate::native::handles;

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_new() -> i64 {
    handles::register::<i64>(0)
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_now(_handle: i64) -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    handles::register::<i64>(millis)
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_fromMillis(_handle: i64, millis: i64) -> i64 {
    handles::register::<i64>(millis)
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_fromComponents(
    _handle: i64,
    year: i32,
    month: i32,
    day: i32,
    hour: i32,
    minute: i32,
    second: i32,
) -> i64 {
    let millis = __axle_stdlib_datetime_buildEpochMillis(year, month, day, hour, minute, second, 0);
    handles::register::<i64>(millis)
}

fn ldt_millis(handle: i64) -> i64 {
    handles::with_or_default::<i64, i64>(handle, 0, |m| *m)
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_getYear(handle: i64) -> i32 {
    __axle_stdlib_datetime_yearOf(ldt_millis(handle))
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_getMonth(handle: i64) -> i32 {
    __axle_stdlib_datetime_monthOf(ldt_millis(handle))
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_getDay(handle: i64) -> i32 {
    __axle_stdlib_datetime_dayOf(ldt_millis(handle))
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_getHour(handle: i64) -> i32 {
    __axle_stdlib_datetime_hourOf(ldt_millis(handle))
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_getMinute(handle: i64) -> i32 {
    __axle_stdlib_datetime_minuteOf(ldt_millis(handle))
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_getSecond(handle: i64) -> i32 {
    __axle_stdlib_datetime_secondOf(ldt_millis(handle))
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_toMillis(handle: i64) -> i64 {
    ldt_millis(handle)
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_plusDays(handle: i64, days: i32) -> i64 {
    handles::register::<i64>(ldt_millis(handle) + (days as i64) * MS_PER_DAY)
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_plusHours(handle: i64, hours: i32) -> i64 {
    handles::register::<i64>(ldt_millis(handle) + (hours as i64) * MS_PER_HOUR)
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_plusMinutes(handle: i64, minutes: i32) -> i64 {
    handles::register::<i64>(ldt_millis(handle) + (minutes as i64) * MS_PER_MIN)
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_plusSeconds(handle: i64, seconds: i32) -> i64 {
    handles::register::<i64>(ldt_millis(handle) + (seconds as i64) * MS_PER_SEC)
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_formatIso(handle: i64) -> AxleString {
    __axle_stdlib_datetime_formatIso8601(ldt_millis(handle))
}

#[axle_native]
fn __axle_stdlib_datetime_LocalDateTime_formatDate(handle: i64) -> AxleString {
    __axle_stdlib_datetime_formatDate(ldt_millis(handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_epoch_is_1970_01_01() {
        let s = __axle_stdlib_datetime_formatIso8601(0);
        assert_eq!(s.as_str(), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn known_date_round_trip() {
        // 2024-02-29 12:34:56.789 UTC = leap day check.
        let m = __axle_stdlib_datetime_buildEpochMillis(2024, 2, 29, 12, 34, 56, 789);
        let s = __axle_stdlib_datetime_formatIso8601(m);
        assert_eq!(s.as_str(), "2024-02-29T12:34:56.789Z");
    }

    #[test]
    fn weekday_known_values() {
        // 1970-01-01 = Thursday (4).
        assert_eq!(__axle_stdlib_datetime_dayOfWeek(0), 4);
        // 2024-01-01 was a Monday (1). 1704067200000 ms.
        let m = __axle_stdlib_datetime_buildEpochMillis(2024, 1, 1, 0, 0, 0, 0);
        assert_eq!(__axle_stdlib_datetime_dayOfWeek(m), 1);
    }

    #[test]
    fn http_date_format() {
        let m = __axle_stdlib_datetime_buildEpochMillis(2024, 1, 1, 0, 0, 0, 0);
        let s = __axle_stdlib_datetime_formatHttpDate(m);
        assert_eq!(s.as_str(), "Mon, 01 Jan 2024 00:00:00 GMT");
    }

    #[test]
    fn parse_iso_round_trip() {
        let mut e = AxleException;
        let m = __axle_stdlib_datetime_parseIso8601(
            AxleString::from_rust("2026-05-10T14:23:45.123Z".to_string()),
            &mut e,
        );
        let s = __axle_stdlib_datetime_formatIso8601(m);
        assert_eq!(s.as_str(), "2026-05-10T14:23:45.123Z");
    }

    #[test]
    fn parse_iso_rejects_garbage() {
        let mut e = AxleException;
        let _ = __axle_stdlib_datetime_parseIso8601(
            AxleString::from_rust("not a date".to_string()),
            &mut e,
        );
        assert_eq!(
            AxleException::last_raised().expect("expected throw").0,
            exception_class_name::PARSE_EXCEPTION
        );
    }

    #[test]
    fn component_extraction_matches_format() {
        let m = __axle_stdlib_datetime_buildEpochMillis(2026, 5, 10, 14, 23, 45, 678);
        assert_eq!(__axle_stdlib_datetime_yearOf(m), 2026);
        assert_eq!(__axle_stdlib_datetime_monthOf(m), 5);
        assert_eq!(__axle_stdlib_datetime_dayOf(m), 10);
        assert_eq!(__axle_stdlib_datetime_hourOf(m), 14);
        assert_eq!(__axle_stdlib_datetime_minuteOf(m), 23);
        assert_eq!(__axle_stdlib_datetime_secondOf(m), 45);
        assert_eq!(__axle_stdlib_datetime_millisecondOf(m), 678);
    }
}
