//! Whether a `synchronized` block emits its monitor, read off the IR.
//!
//! Sema's `monitor_exclusion` concludes, per site, whether anything can observe
//! the exclusion a block asks for. A block whose operand names a confined
//! allocation takes no monitor at all — and that absence is what has to be
//! asserted, because the program's answers are the same either way. The
//! counter-sample carries the other half: a monitor on a `Shared<T>` **must**
//! keep its lock, or the elision has gone too far and the two samples below
//! together are what says so.
//!
//! Read raw (`emit_ir_raw`): the point is what codegen emitted, not what the
//! optimiser left of it.

use std::path::Path;

use axle_codegen::OptLevel;
use axle_common::abi::symbol;

use super::support::{emit_ir_raw, workspace_root};

/// A monitor on a frame-local `Cell` — nothing outside the frame can name it.
const CONFINED: &str =
    "tests/samples/compile_pass/concurrency/synchronized_on_a_confined_local.axle";

/// Four `Thread::run` workers guarding one `Shared<Counter>` — the exclusion is
/// observable, so the lock must survive.
const SHARED: &str =
    "tests/samples/compile_pass/concurrency/synchronized_shared_counter_threads.axle";

/// A counter `main` locks and also hands, through a borrowing parameter, to a
/// task that locks it — the exclusion is observable.
const LAUNCHED: &str =
    "tests/samples/compile_pass/concurrency/synchronized_on_an_object_launched_through_a_parameter.axle";

/// The body of `main`, so a shim `declare` elsewhere in the module is not read
/// as a call.
fn main_body(ir: &str) -> String {
    let start = ir
        .lines()
        .position(|l| l.starts_with("define") && l.contains("@main("))
        .expect("the sample defines main");
    ir.lines()
        .skip(start)
        .take_while(|l| *l != "}")
        .collect::<Vec<_>>()
        .join("\n")
}

fn raw_main_of(sample: &str) -> String {
    let path = workspace_root().join(sample);
    let ir = emit_ir_raw(&path, OptLevel::O1)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(sample).display()));
    main_body(&ir)
}

/// A monitor nothing can contend for is not taken.
#[test]
fn test_a_confined_monitor_emits_no_lock() {
    let body = raw_main_of(CONFINED);
    let calls: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|l| {
            l.contains(&format!("@{}", symbol::MUTEX_LOCK))
                || l.contains(&format!("@{}", symbol::MUTEX_UNLOCK))
        })
        .collect();
    assert!(
        calls.is_empty(),
        "a monitor on a confined local reached the runtime:\n{}",
        calls.join("\n")
    );
}

/// The absence above is not an empty body: the guarded work is still there, so
/// the elision removed the lock and nothing else.
#[test]
fn test_the_confined_sample_still_does_its_work() {
    let body = raw_main_of(CONFINED);
    assert!(
        body.contains("store"),
        "the guarded increment left no store behind:\n{body}"
    );
    assert!(
        body.contains("br "),
        "the loop left no branch behind:\n{body}"
    );
}

/// A task launched through a parameter the launching function borrows still
/// contends for the object: the monitor in `main` is taken, not elided as if
/// the allocation were confined to the frame.
#[test]
fn test_a_monitor_on_an_object_launched_through_a_parameter_keeps_its_lock() {
    let body = raw_main_of(LAUNCHED);
    assert!(
        body.lines()
            .any(|l| l.contains(" call ") && l.contains(&format!("@{}", symbol::MUTEX_LOCK))),
        "the monitor on an object a task also locks was elided:\n{body}"
    );
}

/// The elision must not reach a monitor another thread can contend for. Four
/// `Thread::run` workers guard one `Shared<Counter>`, so the lock is load
/// bearing and must survive in the worker's body.
#[test]
fn test_a_shared_monitor_keeps_its_lock() {
    let path = workspace_root().join(SHARED);
    let ir = emit_ir_raw(&path, OptLevel::O1).expect("the shared sample compiles");
    // A `declare` names the symbol without anything calling it.
    assert!(
        ir.lines()
            .any(|l| l.contains(" call ") && l.contains(&format!("@{}", symbol::MUTEX_LOCK))),
        "a `Shared<T>` monitor lost its lock — the elision went too far"
    );
}
