//! IR-text guard: a small method's growth tail is kept out of line.
//!
//! Folded whole, every call site of `reserve` carries its allocation and copy
//! loop; split, the callers carry the capacity test and a call, and the one
//! function that allocates a buffer of a run-time size is the tail, marked so
//! the optimiser cannot fold it back.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/functions/outlined_tail_writes_through_self.axle";
const TAIL: &str = "@\"Sink.reserve$tail\"";

/// The name of every function whose body calls `malloc`, or `calloc` for one
/// member, with a size computed at run time.
fn dynamic_allocators(ir: &str) -> Vec<&str> {
    let mut current = None;
    let mut found = Vec::new();
    for line in ir.lines() {
        if line.starts_with("define ") {
            current = line.split(" @").nth(1).and_then(|r| r.split('(').next());
        } else if line.contains("@malloc(i64 %") || line.contains("@calloc(i64 1, i64 %") {
            found.extend(current.take());
        }
    }
    found
}

#[test]
fn test_branch_outline_keeps_the_growth_tail_out_of_line() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O3).expect("O3 emit of the growth sample");
    let define = ir
        .lines()
        .find(|l| l.starts_with("define") && l.contains(TAIL))
        .unwrap_or_else(|| panic!("the tail is emitted as its own function:\n{ir}"));
    let group = define
        .rsplit('#')
        .next()
        .and_then(|g| g.split_whitespace().next())
        .expect("the tail carries an attribute group");
    let attrs = ir
        .lines()
        .find(|l| l.starts_with(&format!("attributes #{group} = ")))
        .expect("the group is defined");
    assert!(
        attrs.contains("noinline"),
        "the tail stays out of line: {attrs}"
    );
    assert_eq!(
        dynamic_allocators(&ir),
        vec![&TAIL[1..]],
        "only the tail allocates a run-time-sized buffer"
    );
}
