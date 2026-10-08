//! A stdlib atomic-cell method is an instruction, never a call into the shim.
//!
//! Sema stamps the hardware-atomic lowering on the method's stub and the call
//! lowerer reads it. A call that reached the shim anyway still produces the
//! right answer, so the exit code cannot tell the two apart: only the emitted IR
//! can. The raw `-O1` text is read, since the optimiser's own inlining of the
//! shim would otherwise hide whether codegen emitted the call.
use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/concurrency/atomic_cell_ops_are_inline_and_keep_their_answers.axle";

/// The body of `main`, so a shim `declare` elsewhere in the module is not read
/// as a call.
fn main_body(ir: &str) -> String {
    let start = ir
        .find("define ")
        .and_then(|_| {
            ir.lines()
                .position(|l| l.starts_with("define") && l.contains("@main("))
        })
        .expect("the sample defines main");
    ir.lines()
        .skip(start)
        .take_while(|l| *l != "}")
        .collect::<Vec<_>>()
        .join("\n")
}

fn raw_main() -> String {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("raw emit");
    main_body(&ir)
}

/// No operation of the three classes is a `call` into its native shim.
#[test]
fn test_atomic_methods_do_not_call_their_native_shim() {
    let body = raw_main();
    let calls: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|l| l.contains("call ") && l.contains("__axle_stdlib_concurrent_Atomic"))
        .filter(|l| !l.contains("_new") && !l.contains("___release"))
        .collect();
    assert!(
        calls.is_empty(),
        "an atomic method reached the shim as a call:\n{}",
        calls.join("\n")
    );
}

/// The instructions are there, so the absence above is not an empty body — and
/// every one carries the strongest ordering, since a weaker one would still
/// answer right on a test machine and race on another.
#[test]
fn test_atomic_methods_emit_the_hardware_instructions_sequentially_consistent() {
    let body = raw_main();
    for (needle, ordering) in [
        ("atomicrmw add", "seq_cst"),
        ("atomicrmw sub", "seq_cst"),
        ("atomicrmw xchg", "seq_cst"),
        ("cmpxchg", "seq_cst seq_cst"),
        ("load atomic", "seq_cst"),
        ("store atomic", "seq_cst"),
    ] {
        let sites: Vec<&str> = body.lines().filter(|l| l.contains(needle)).collect();
        assert!(!sites.is_empty(), "main holds no `{needle}`:\n{body}");
        for site in sites {
            assert!(
                site.contains(ordering),
                "`{needle}` is not `{ordering}`:\n{site}"
            );
        }
    }
}

/// A null handle must not be dereferenced: every access sits behind the guard.
#[test]
fn test_atomic_methods_guard_a_null_handle() {
    let body = raw_main();
    assert!(
        body.contains("atomic_is_null"),
        "the access is not behind the null test:\n{body}"
    );
}
