//! An owned `string` that nothing binds, and one bound but handed to a reader,
//! must both still be released.
//!
//! Neither is visible in a program's output: the buffer is simply never freed,
//! so the program is correct and grows. The measurements that found these
//! were RSS deltas over a million iterations — 32 MB
//! against a 1.7 MB floor — which no exit code and no sample harness reports. So
//! the guard is the emitted release: `axle_string_free` inside the loop that
//! produced the buffer.
//!
//! Read on the **raw** module. Even `-O1` runs `simplifycfg`, and the whole point
//! is what codegen emitted from the ownership stamp, not what survives.

use super::support::{emit_ir_raw, workspace_root};
use axle_codegen::OptLevel;

/// A producer whose result nothing binds — `acc + I64::toString(j).length`.
///
/// `materialize_temps` must reach it through the arithmetic operand to bind it at
/// all; before it descended those, the buffer had no local and nothing freed it.
const UNBOUND_PRODUCER: &str =
    "tests/samples/compile_pass/memory/string_temp_in_an_operand_is_released.axle";

/// A bound producer handed to a container method that only reads it —
/// `m.getOrDefault(k, -1)`.
///
/// The binding exists; what suppressed the release was the callee being a carried
/// stdlib body, for which the retention analysis computed no facts at all and the
/// caller therefore assumed retention.
const READ_BY_A_CARRIED_BODY: &str =
    "tests/samples/compile_pass/memory/string_handed_to_a_reader_is_released.axle";

/// `@axle_string_free` **call sites inside `main`**, read off the raw module.
///
/// Scoped to `main` because the count is otherwise meaningless: a program holding
/// a `HashMap<string, _>` emits the same call in the map's synthesised teardown,
/// so a whole-module count stays non-zero while the caller's own release is
/// missing. That is the trap `owned_string_elems_ir` fell into once already —
/// the assertion has to name the function whose decision is under test.
fn string_frees_in_main(sample: &str) -> usize {
    let ir = emit_ir_raw(&workspace_root().join(sample), OptLevel::O1)
        .unwrap_or_else(|e| panic!("raw IR emit for {sample}: {e}"));
    let Some(start) = ir.find("define i32 @main(") else {
        panic!("no `main` definition in the raw module for {sample}:\n{ir}");
    };
    let body = &ir[start..];
    let end = body.find("\n}").map(|i| i + 2).unwrap_or(body.len());
    body[..end]
        .lines()
        .filter(|l| l.contains("call") && l.contains("@axle_string_free"))
        .count()
}

/// The unbound producer's buffer is released by the function that produced it.
#[test]
fn string_temp_in_an_operand_is_released() {
    let n = string_frees_in_main(UNBOUND_PRODUCER);
    assert!(
        n >= 1,
        "an owned `string` produced inside an arithmetic operand must be bound \
         and released — `main` issues {n} `axle_string_free` call(s)"
    );
}

/// The buffer handed to a reading stdlib method is released by its caller.
#[test]
fn string_handed_to_a_reading_stdlib_method_is_released() {
    let n = string_frees_in_main(READ_BY_A_CARRIED_BODY);
    assert!(
        n >= 1,
        "a `string` passed to a stdlib method that only reads it stays the \
         caller's and must be released at scope exit — `main` issues {n} \
         `axle_string_free` call(s), so the map's own teardown is doing all the \
         freeing there is"
    );
}
