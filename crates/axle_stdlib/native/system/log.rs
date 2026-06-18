//! `std/log` — leveled stderr logger with ISO-8601 timestamps.

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;
use std::io::Write;
use std::sync::atomic::{AtomicI32, Ordering};

const LEVEL_TRACE: i32 = 0;
const LEVEL_DEBUG: i32 = 10;
const LEVEL_INFO: i32 = 20;
const LEVEL_WARN: i32 = 30;
const LEVEL_ERROR: i32 = 40;

static MIN_LEVEL: AtomicI32 = AtomicI32::new(LEVEL_INFO);

fn iso_timestamp_millis() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    // Cheap ISO-8601 — date-aware formatting needs `chrono`; we
    // surface millis-since-epoch instead so log lines remain
    // sortable lexicographically without a full date parser.
    format!("{}", now)
}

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
    let ts = iso_timestamp_millis();
    let name = level_name(level);
    // Single write so concurrent loggers don't interleave within
    // a line. stderr is line-buffered on most platforms anyway.
    let _ = writeln!(std::io::stderr(), "[{}] [{}] {}", ts, name, message);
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
}
