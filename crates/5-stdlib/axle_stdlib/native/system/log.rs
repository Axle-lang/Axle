//! `std/log` — leveled stderr logger.
//!
//! Entry: a level and a message, from any thread. Exit: at most one line on
//! stderr per call, written whole in one `eprint_bytes` call.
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
    let line = format!(
        "[{}] [{}] {}\n",
        wall_clock_millis(),
        level_name(level),
        message
    );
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
    fn test_level_name_clamps_out_of_range_levels() {
        assert_eq!(level_name(i32::MIN), "TRACE");
        assert_eq!(level_name(i32::MAX), "ERROR");
    }
}
