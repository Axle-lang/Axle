//! IR-text guard: a read-only function that can trap keeps its trap.
//!
//! LLVM reads `mustprogress` on a function that writes no memory as `willreturn`,
//! whatever the body calls. A call it then judges dead is deleted, and the abort
//! on the callee's error path goes with it, so an out-of-range index stops
//! failing. Codegen therefore stamps `mustprogress` only on a function that may
//! write, and the optimised module still has to reach the trap.

use axle_codegen::OptLevel;

use super::support::{attribute_group, emit_ir, function_body, raw_ir_at, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/arrays/index_i64_min_on_a_dynamic_array_traps.axle";

const GUARDED_READER: &str = "readAt";
const TRAP: &str = "axle_panic_oob";

#[test]
fn a_read_only_function_carries_no_mustprogress() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O2);
    let define = ir
        .lines()
        .find(|l| l.starts_with("define ") && l.contains(&format!("@{GUARDED_READER}(")))
        .unwrap_or_else(|| panic!("the module defines `{GUARDED_READER}`:\n{ir}"));
    let attributes = attribute_group(&ir, define);
    assert!(
        attributes.contains("memory(argmem: read)"),
        "the reader must still be declared read-only, or this guard measures nothing:\n{attributes}"
    );
    assert!(
        !attributes.contains("mustprogress"),
        "a read-only function must not claim forward progress:\n{attributes}"
    );
}

#[test]
fn the_trap_of_a_read_only_function_survives_optimisation() {
    for level in [OptLevel::O2, OptLevel::O3] {
        let ir = emit_ir(&workspace_root().join(SAMPLE), level)
            .unwrap_or_else(|e| panic!("{level:?} emit of {SAMPLE}: {e}"));
        let reaches_trap = [GUARDED_READER, TRAP]
            .iter()
            .any(|callee| function_body(&ir, "main").contains(&format!("@{callee}(")));
        assert!(
            reaches_trap,
            "`main` must still reach the bounds trap at {level:?}:\n{}",
            function_body(&ir, "main")
        );
    }
}
