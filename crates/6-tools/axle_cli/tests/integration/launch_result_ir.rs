//! What becomes of a launch's value, read off the emitted IR.
//!
//! One `i64` handle ABI carries a task's value to its `await`, so a composite
//! is boxed on the worker side and unboxed by the consumer. A `Thread`'s
//! `join()` yields `void`, so nothing will ever narrow its value: widening one
//! into the slot would leave it owned by nobody, and the worker releases it in
//! place instead. Both dispositions are invisible in a program's answers — a
//! leaked value changes no exit code, and a boxed one is unboxed correctly
//! either way — so the emitted IR is the only witness there is.
//!
//! Read raw (`emit_ir_raw`): the optimiser folds the boxing and the release
//! blocks into the callers before `emit_ir` sees them.

use axle_common::abi::symbol;

use super::support::{call_needle, call_sites, function_body, raw_ir, spawn_thunk_body};

/// A task whose result is a struct — it must cross the handle slot.
const TASK_COMPOSITE: &str = "tests/samples/compile_pass/concurrency/spawn_struct_return.axle";

/// A task whose result is a scalar, and whose value owns nothing.
const TASK_SCALAR: &str = "tests/samples/compile_pass/concurrency/spawn_await_basic.axle";

/// A task whose result is an object with a destructor, abandoned by a
/// `.timeout` — the release pair the door takes is what frees it.
const TASK_ABANDONED: &str =
    "tests/samples/compile_pass/concurrency/timeout_abandoned_task_result_is_released_once.axle";

/// Its sibling whose task runs to its end without waiting: the thunk's door.
const TASK_AWAITED: &str =
    "tests/samples/compile_pass/concurrency/awaited_object_is_destroyed_by_its_awaiter.axle";

/// A `Thread` entry returning a fresh `T[]`, consumed by nobody.
const THREAD_ARRAY: &str = "tests/samples/compile_pass/memory/thread_result_array_is_released.axle";

/// A `Thread` entry returning a struct whose field is a fresh `T[]`.
const THREAD_STRUCT: &str =
    "tests/samples/compile_pass/memory/thread_result_struct_is_released.axle";

/// A `Thread` entry returning a stdlib handle — an `i64` registry index, not
/// storage, so its release is a call to the class's `__release`.
const THREAD_HANDLE: &str =
    "tests/samples/compile_pass/memory/thread_result_handle_is_released.axle";

/// A `Thread` entry minting a fresh `string`, and one handing back the `own`
/// `string` its caller transferred in. Both results are the worker's to free.
const THREAD_STRING: &str =
    "tests/samples/compile_pass/memory/thread_result_string_is_released.axle";

const THREAD_FORWARDED_STRING: &str = "tests/samples/compile_pass/memory/thread_entry_forwarding_its_own_string_is_released_by_the_worker.axle";

/// A task's composite result is boxed and handed over the slot: the consumer's
/// `await` unboxes it, and only the thunk's own return carries it.
#[test]
fn test_a_task_composite_result_is_boxed_into_the_slot() {
    let ir = raw_ir(TASK_COMPOSITE);
    let thunk = spawn_thunk_body(&ir);
    assert!(
        thunk.contains("thunk.composite.box"),
        "the result must be boxed for the slot:\n{thunk}"
    );
    assert!(
        thunk.contains("thunk.composite.merge"),
        "the boxed and raised paths must join into one return:\n{thunk}"
    );
    assert!(
        !thunk.contains("thunk.result.release"),
        "a value the `await` consumes must not be released by the worker:\n{thunk}"
    );
}

/// The other end of the slot: the consumer loads the box the worker made and
/// frees it. The transfer costs one allocation and settles no ownership
/// question at the boundary — the box, not the value, is what changes hands.
#[test]
fn test_a_task_composite_result_is_unboxed_and_freed_by_its_awaiter() {
    let ir = raw_ir(TASK_COMPOSITE);
    let main = function_body(&ir, "main");
    assert!(
        main.contains("await_box_load"),
        "the awaiter must load the boxed composite:\n{main}"
    );
    assert_eq!(
        call_sites(main, &call_needle(symbol::SPAWN_ARGS_FREE)).len(),
        1,
        "the awaiter must free the box it loaded:\n{main}"
    );
}

/// A scalar rides the slot itself, so the consumer neither boxes nor frees:
/// the two halves of the composite path are chosen by the result's shape.
#[test]
fn test_a_task_scalar_result_is_narrowed_without_a_box() {
    let ir = raw_ir(TASK_SCALAR);
    let main = function_body(&ir, "main");
    assert!(
        !main.contains("await_box_load")
            && call_sites(main, &call_needle(symbol::SPAWN_ARGS_FREE)).is_empty(),
        "a scalar needs no box:\n{main}"
    );
}

/// A `Thread` entry's value never reaches the slot: the thunk answers a
/// constant, so what the worker built cannot be mistaken for a handed value.
#[test]
fn test_a_thread_result_is_never_boxed_into_the_slot() {
    for sample in [THREAD_ARRAY, THREAD_STRUCT] {
        let ir = raw_ir(sample);
        let thunk = spawn_thunk_body(&ir);
        assert!(
            !thunk.contains("thunk.composite.box"),
            "{sample} boxed a value nobody consumes:\n{thunk}"
        );
        assert_eq!(
            thunk.lines().filter(|l| l.trim() == "ret i64 0").count(),
            1,
            "{sample} must answer a constant over the slot:\n{thunk}"
        );
    }
}

/// The worker releases a discarded `T[]` in place, through the element-walked
/// free, under a null test — a target that raised left an undefined value.
#[test]
fn test_a_thread_array_result_is_freed_by_its_worker() {
    let ir = raw_ir(THREAD_ARRAY);
    let thunk = spawn_thunk_body(&ir);
    assert!(
        thunk.contains("thunk.result.release:"),
        "the discarded array needs a release edge:\n{thunk}"
    );
    assert!(
        thunk.contains(symbol::HUGE_FREE),
        "the release must free the buffer, not just name the edge:\n{thunk}"
    );
    assert!(
        thunk.contains("arr.free.guard"),
        "the free must be guarded, or a raised target's undefined value is freed:\n{thunk}"
    );
}

/// A discarded `string` result is freed by the worker through
/// `axle_string_free` — the `SlotDropKind` path, not the walked one. The
/// buffer is the entry's: a minted concat is freed once, and an `own`
/// parameter handed back is the caller's buffer coming home.
#[test]
fn test_a_thread_string_result_is_freed_by_its_worker() {
    for sample in [THREAD_STRING, THREAD_FORWARDED_STRING] {
        let ir = raw_ir(sample);
        let thunk = spawn_thunk_body(&ir);
        assert_eq!(
            call_sites(thunk, &call_needle(symbol::STRING_FREE)).len(),
            1,
            "{sample} must free exactly the string it built:\n{thunk}"
        );
    }
}

/// A struct result no `SlotDropKind` names is released by running its
/// destructor on the spilled aggregate, which is what reaches the `T[]` field.
#[test]
fn test_a_thread_struct_result_runs_its_destructor() {
    let ir = raw_ir(THREAD_STRUCT);
    let thunk = spawn_thunk_body(&ir);
    assert!(
        thunk.contains("thunk.result.release:"),
        "the discarded struct needs a release edge:\n{thunk}"
    );
    assert!(
        thunk.contains("thunk.result.slot"),
        "the aggregate must be spilled to be destructed:\n{thunk}"
    );
    assert!(
        thunk.contains("__dtor"),
        "the release must run the struct's destructor:\n{thunk}"
    );
}

/// A handle result no `SlotDropKind` names is released by calling the class's
/// native `__release` over the `i64` index the worker built — the same call a
/// scope-exit `CloseStdlibHandle` makes, not a `free` of a value that is a
/// number.
///
/// The allocation count cannot be the witness: the mint and the release both
/// run inside the runtime, which the `--alloc-stats` redirect does not reach.
#[test]
fn test_a_thread_handle_result_is_released_by_its_worker() {
    let ir = raw_ir(THREAD_HANDLE);
    let thunk = spawn_thunk_body(&ir);
    assert!(
        thunk.contains("openHandle"),
        "the thunk must enter the entry, or the release proves nothing:\n{thunk}"
    );
    assert!(
        thunk.contains("thunk.result.release:"),
        "the discarded handle needs a release edge:\n{thunk}"
    );
    let releases = call_sites(thunk, "AtomicI32___release");
    assert_eq!(
        releases.len(),
        1,
        "the worker must call the handle's `__release` exactly once, not free \
         the index:\n{thunk}"
    );
}

/// Nothing is released on the path a raising target leaves: it returned an
/// undefined value, and the release reads it.
#[test]
fn test_a_raising_target_releases_nothing() {
    let ir = raw_ir(THREAD_ARRAY);
    let thunk = spawn_thunk_body(&ir);
    assert!(
        thunk.lines().any(|l| l.trim()
            == "br i1 %has_exception.call, label %thunk.result.release.end, label %thunk.result.release"),
        "the raise must branch past the release:\n{thunk}"
    );
}

/// A task's value may be abandoned — a `.timeout` that gave up on the handle —
/// so the launch hands the door the release that would have run. The pair is
/// the runtime-named kind and the class destructor beside it, whichever door
/// the form of the launched function takes.
#[test]
fn test_a_task_with_an_owned_result_hands_its_door_the_release() {
    const THUNK_KIND_ARGUMENT: usize = 2;
    const MACHINE_KIND_ARGUMENT: usize = 5;
    for (sample, door, kind) in [
        (
            TASK_AWAITED,
            symbol::TASK_SPAWN_RELEASING,
            THUNK_KIND_ARGUMENT,
        ),
        (TASK_ABANDONED, symbol::CORO_LAUNCH, MACHINE_KIND_ARGUMENT),
    ] {
        let ir = raw_ir(sample);
        let launch = call_sites(&ir, &call_needle(door))
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("{sample} launches through `{door}`"));
        let arguments = arguments_of(&launch);
        assert_ne!(arguments[kind], "i64 0", "no kind of release:\n{launch}");
        assert!(
            arguments[kind + 1].contains("__dtor"),
            "the release an object needs is its destructor:\n{launch}"
        );
    }
}

/// The arguments of a call as written, a constant expression's own commas kept
/// inside the argument they belong to.
fn arguments_of(call: &str) -> Vec<&str> {
    let opened = call.find('(').expect("a call has an argument list") + 1;
    let mut arguments = Vec::new();
    let (mut depth, mut start) = (0_usize, opened);
    for (at, character) in call.char_indices().skip_while(|(at, _)| *at < opened) {
        match character {
            '(' => depth += 1,
            ')' if depth == 0 => {
                arguments.push(call[start..at].trim());
                break;
            }
            ')' => depth -= 1,
            ',' if depth == 0 => {
                arguments.push(call[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    arguments
}
