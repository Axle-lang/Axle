//! IR-text guard: a dynamic array's length load carries `!range [0, i64::MAX)`.
//!
//! The header's count is an `i64` that is never negative. Stated on the load,
//! it lets LLVM read an unsigned bounds compare and a signed one as the same
//! test, and fold a `len - 1` that cannot wrap. The assertion reads the metadata
//! node the load names, so a load with some other `!range` does not pass.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// Indexes a `malloc<i32>(4)` array through a parameter, so the guard reads
/// the length out of the header rather than a folded constant.
const SAMPLE: &str =
    "tests/samples/compile_pass/arrays/index_i64_min_on_a_dynamic_array_traps.axle";

/// The metadata id a line attaches as `!range`, e.g. `!3` out of `, !range !3`.
fn range_id(line: &str) -> Option<&str> {
    let rest = &line[line.find("!range ")? + "!range ".len()..];
    Some(rest.split([',', ' ']).next().unwrap_or(rest))
}

#[test]
fn test_dynamic_array_length_load_carries_a_non_negative_range() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O0).expect("O0 emit of the dynamic-index sample");

    let loads: Vec<&str> = ir
        .lines()
        .filter(|l| l.contains("%idx.len = load i64"))
        .collect();
    assert!(
        !loads.is_empty(),
        "the sample must read a length out of a header, or the assertion below \
         checks nothing. IR:\n{ir}"
    );
    for load in loads {
        let id = range_id(load).unwrap_or_else(|| panic!("length load without `!range`: {load}"));
        let node = format!("{id} = !{{i64 0, i64 9223372036854775807}}");
        assert!(
            ir.lines().any(|l| l.trim() == node),
            "`{load}` names {id}, which is not `[0, i64::MAX)`. IR:\n{ir}"
        );
    }
}
