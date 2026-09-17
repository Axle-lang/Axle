//! IR-text guard: a chunk the machine refused aborts before the constructor
//! stores through it.
//!
//! `axle_arena_alloc_slow` answers a refused chunk with null. The inlined
//! allocation hands its result straight to the zero-init and the constructor,
//! so a null that reaches them is a store to address zero — a segfault where
//! every other allocation tier prints why it stopped. The slow call therefore
//! goes through the checked-allocation door, and that is a property of the
//! emitted IR, not of any program's exit code: no sample can make the machine
//! refuse a chunk.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// A loop whose allocation must outlive its iteration, so escape analysis
/// cannot sink it to the frame and the arena bump is emitted.
const SAMPLE: &str = "tests/samples/compile_pass/memory/arena_loop_reads_no_thread_local.axle";

/// The trimmed lines from the one starting with `from` onwards.
fn lines_from<'a>(ir: &'a str, from: &str) -> Vec<&'a str> {
    ir.lines()
        .map(str::trim)
        .skip_while(|l| !l.starts_with(from))
        .collect()
}

#[test]
fn test_arena_slow_path_aborts_on_a_refused_chunk() {
    let path = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the arena sample must compile");

    // The call carries return attributes between `call` and `ptr`, so the line
    // is found by its result name.
    let after_call = lines_from(&ir, "%arena.slow.ptr = call ");
    assert!(
        !after_call.is_empty(),
        "the sample must emit the arena slow path — IR:\n{ir}"
    );
    // The compare must come before the first store the slow block emits after
    // the call — the cursor commit, then the constructor's writes.
    let checked = after_call
        .iter()
        .take_while(|l| !l.starts_with("store "))
        .any(|l| l.contains("icmp eq ptr %arena.slow.ptr, null"));
    assert!(
        checked,
        "the slow path's result reaches a store unchecked, so a refused chunk \
         is a store to address zero — IR:\n{ir}"
    );

    let abort = lines_from(&ir, "arena.slow.null.panic:");
    let aborts = abort
        .iter()
        .take_while(|l| !l.is_empty())
        .any(|l| l.contains("call void @axle_panic_msg("));
    assert!(
        aborts,
        "the refusal block must abort through axle_panic_msg — IR:\n{ir}"
    );
    assert!(
        ir.contains("arena allocation: out of memory"),
        "the abort must name the arena as the allocator that ran dry — IR:\n{ir}"
    );
}
