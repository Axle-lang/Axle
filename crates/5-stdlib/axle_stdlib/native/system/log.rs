//! `std/log` — leveled stderr logger.
//!
//! Entry: a level and a message, from any thread. Exit: at most one line on
//! stderr per call, written whole in one `eprint_bytes` call. A control
//! character in the message is written as an escape, so a message cannot start
//! a second record: a reader that takes a line for an entry sees one per call.
//!
//! The write goes through [`axle_runtime::diag::eprint_bytes`] rather than
//! `std::io::stderr()`. std's handle is reached through a thread-local with a
//! destructor, and the linker keeps that destructor as a root into `std`'s
//! panic hook, backtrace reader and symbol demangler — in every compiled
//! program, whether or not anything ever logs. Nothing is truncated on the
//! way: the runtime writer takes the bytes as given.

use core::sync::atomic::{AtomicI32, Ordering};

use axle_runtime::diag::eprint_bytes;
use axle_runtime::marshal::AxleString;
use axle_runtime::os_time::wall_clock_millis;
use axle_stdlib_macros::axle_native;

const LEVEL_TRACE: i32 = 0;
const LEVEL_DEBUG: i32 = 10;
const LEVEL_INFO: i32 = 20;
const LEVEL_WARN: i32 = 30;
const LEVEL_ERROR: i32 = 40;

static MIN_LEVEL: AtomicI32 = AtomicI32::new(LEVEL_INFO);

fn level_name(level: i32) -> &'static str {
    match level {
        l if l <= LEVEL_TRACE => "TRACE",
        l if l <= LEVEL_DEBUG => "DEBUG",
        l if l <= LEVEL_INFO => "INFO",
        l if l <= LEVEL_WARN => "WARN",
        _ => "ERROR",
    }
}

/// The message with every control character spelled as an escape: `\n`, `\r`
/// and `\t` by name, any other as `\xNN`, and a backslash doubled so an escape
/// in the output is never one the caller wrote.
fn escape_message(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    for ch in message.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if control.is_control() => {
                out.push_str(&format!("\\x{:02x}", u32::from(control)));
            }
            other => out.push(other),
        }
    }
    out
}

/// One log line, terminator included.
fn format_line(millis: i64, level: i32, message: &str) -> String {
    format!(
        "[{}] [{}] {}\n",
        millis,
        level_name(level),
        escape_message(message)
    )
}

fn emit(level: i32, message: &str) {
    if level < MIN_LEVEL.load(Ordering::Relaxed) {
        return;
    }
    // Milliseconds since the epoch rather than a calendar rendering: a
    // date-aware format needs a full civil-time conversion, and the raw figure
    // still sorts lexicographically, which is what a log reader wants of it.
    //
    // Composed first and written once, terminator included, so two threads
    // logging at the same moment cannot interleave inside a line.
    let line = format_line(wall_clock_millis(), level, message);
    eprint_bytes(line.as_bytes());
}

#[axle_native]
fn __axle_stdlib_log___setLevelRaw(level: i32) {
    MIN_LEVEL.store(level, Ordering::Relaxed);
}

#[axle_native]
fn __axle_stdlib_log___getLevelRaw() -> i32 {
    MIN_LEVEL.load(Ordering::Relaxed)
}

#[axle_native]
fn __axle_stdlib_log_trace(message: AxleString) {
    emit(LEVEL_TRACE, message.as_str());
}

#[axle_native]
fn __axle_stdlib_log_debug(message: AxleString) {
    emit(LEVEL_DEBUG, message.as_str());
}

#[axle_native]
fn __axle_stdlib_log_info(message: AxleString) {
    emit(LEVEL_INFO, message.as_str());
}

#[axle_native]
fn __axle_stdlib_log_warn(message: AxleString) {
    emit(LEVEL_WARN, message.as_str());
}

#[axle_native]
fn __axle_stdlib_log_error(message: AxleString) {
    emit(LEVEL_ERROR, message.as_str());
}

#[axle_native]
fn __axle_stdlib_log___isEnabledRaw(level: i32) -> bool {
    level >= MIN_LEVEL.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_filter_round_trip() {
        let original = __axle_stdlib_log___getLevelRaw();
        __axle_stdlib_log___setLevelRaw(LEVEL_WARN);
        assert_eq!(__axle_stdlib_log___getLevelRaw(), LEVEL_WARN);
        assert!(!__axle_stdlib_log___isEnabledRaw(LEVEL_INFO));
        assert!(__axle_stdlib_log___isEnabledRaw(LEVEL_ERROR));
        __axle_stdlib_log___setLevelRaw(original); // restore for other tests
    }

    #[test]
    fn level_name_matches_constants() {
        assert_eq!(level_name(LEVEL_TRACE), "TRACE");
        assert_eq!(level_name(LEVEL_DEBUG), "DEBUG");
        assert_eq!(level_name(LEVEL_INFO), "INFO");
        assert_eq!(level_name(LEVEL_WARN), "WARN");
        assert_eq!(level_name(LEVEL_ERROR), "ERROR");
    }

    #[test]
    fn test_a_message_with_line_breaks_stays_on_one_line() {
        let line = format_line(7, LEVEL_INFO, "a\nb\r[9] [ERROR] forged");
        assert_eq!(line.matches('\n').count(), 1, "got: {line:?}");
        assert_eq!(line, "[7] [INFO] a\\nb\\r[9] [ERROR] forged\n");
    }

    #[test]
    fn test_other_control_characters_are_written_as_hex_escapes() {
        assert_eq!(escape_message("a\u{1b}[31mb\u{0}"), "a\\x1b[31mb\\x00");
        assert_eq!(escape_message("tab\there"), "tab\\there");
    }

    #[test]
    fn test_a_backslash_is_doubled_so_an_escape_is_never_the_callers() {
        assert_eq!(escape_message("a\\nb"), "a\\\\nb");
        assert_eq!(escape_message("plain text é"), "plain text é");
    }

    #[test]
    fn test_level_name_clamps_out_of_range_levels() {
        assert_eq!(level_name(i32::MIN), "TRACE");
        assert_eq!(level_name(i32::MAX), "ERROR");
    }
}
