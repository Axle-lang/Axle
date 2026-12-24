//! `--alloc-stats` on the memory faults an exit code does not show: a block
//! nothing released is listed with its size, a read of a released block answers
//! the freed pattern, and a program that releases everything lists nothing.
//!
//! Every build is at `-O0`, where no allocation or load is optimised away.

use axle_common::abi::alloc_report::{self, LINE_PREFIX};

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, field, is_tally_line, AllocCounter};

/// Build `source` with the counter and return `(exit code, stderr)`.
fn measured(source: &str, tag: &str) -> (Option<i32>, String) {
    build_source_and_run_at(source, AllocCounter::Counted, tag, OptLevel::O0)
}

/// The line that totals the live blocks, when the report carries one.
fn live_total_line(stderr: &str) -> Option<&str> {
    let opening = format!("{LINE_PREFIX}{}=", alloc_report::LIVE_BLOCKS);
    stderr.lines().find(|line| line.starts_with(&opening))
}

/// Three blocks nothing frees are listed as one group of three.
#[test]
fn test_alloc_stats_lists_the_blocks_still_live_at_exit() {
    const LEAKS: &str = r#"
use std::ffi::libc::libc_malloc;

fn main() : i32 {
    var i : i64 = 0;
    while (i < 3) {
        let block : ptr = libc_malloc(40);
        i = i + 1;
    }
    return 0;
}
"#;
    let (code, stderr) = measured(LEAKS, "live_listed");
    assert_eq!(code, Some(0));
    let total = live_total_line(&stderr).unwrap_or_else(|| panic!("no live total:\n{stderr}"));
    assert!(field(total, alloc_report::LIVE_BLOCKS) >= 3, "{stderr}");
    assert!(
        stderr.contains("axle-alloc-stats: live size=40 count=3 kind=block"),
        "{stderr}"
    );
}

/// A program that releases what it allocates prints no listing at all.
#[test]
fn test_alloc_stats_lists_nothing_for_a_program_that_releases_everything() {
    const CLEAN: &str = r#"
use std::ffi::libc::libc_malloc;
use std::ffi::libc::libc_free;

fn main() : i32 {
    var i : i64 = 0;
    while (i < 3) {
        let block : ptr = libc_malloc(40);
        libc_free(block);
        i = i + 1;
    }
    return 0;
}
"#;
    let (code, stderr) = measured(CLEAN, "live_none");
    assert_eq!(code, Some(0));
    assert!(live_total_line(&stderr).is_none(), "{stderr}");
    let tally = stderr
        .lines()
        .find(|line| is_tally_line(line))
        .unwrap_or_else(|| panic!("no tally:\n{stderr}"));
    assert_eq!(
        field(tally, alloc_report::ALLOCS),
        field(tally, alloc_report::FREES),
        "{stderr}"
    );
}

/// A read through a pointer whose block was released answers the freed pattern,
/// not the value written before. The word read sits past the head of the block,
/// where the allocator writes its own bookkeeping.
#[test]
fn test_alloc_stats_read_after_free_answers_the_freed_pattern() {
    const STALE_READ: &str = r#"
use std::ffi::libc::libc_malloc;
use std::ffi::libc::libc_free;

fn main() : i32 {
    let raw : ptr = libc_malloc(512);
    var seen : i64 = 0;
    unsafe {
        var word : ptr<i64> = ((raw as i64) + 128) as ptr<i64>;
        *word = 12345;
        libc_free(raw);
        seen = *word;
    }
    let pattern : i64 = 0 - 2459565876494606883;
    if (seen != pattern) { return 1; }
    return 0;
}
"#;
    let (code, stderr) = measured(STALE_READ, "stale_read");
    assert_eq!(
        code,
        Some(0),
        "the freed block kept its old bytes:\n{stderr}"
    );
}

/// A second release of one block stops the program at that call, naming it.
#[test]
fn test_alloc_stats_second_release_stops_the_program() {
    const TWICE: &str = r#"
use std::ffi::libc::libc_malloc;
use std::ffi::libc::libc_free;

fn main() : i32 {
    let raw : ptr = libc_malloc(24);
    libc_free(raw);
    libc_free(raw);
    return 0;
}
"#;
    let (code, stderr) = measured(TWICE, "double_free");
    assert_ne!(code, Some(0), "{stderr}");
    assert!(stderr.contains("DOUBLE FREE"), "{stderr}");
    assert!(stderr.contains("(24 bytes)"), "{stderr}");
}
