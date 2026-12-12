//! IR guards for the two facts of a `try`/`catch`/`finally` site an exit code
//! cannot see: that the `finally` runs on *every* edge out of the construct, and
//! that a multi-catch clause tests every member of its union.
//!
//! `finally` runs on three kinds of exit, and two of them head somewhere other
//! than the shared normal-completion block, so the body is lowered a second time
//! inline: a `return` out of the try or the catch body, and the rethrow tail a
//! class no clause accepted falls through. A body skipped on one of those edges
//! is a cleanup that silently does not run — the nominal program still answers
//! right, because the edge is the one a well-behaved run does not take.
//!
//! The dispatch chain tests the thrown class id against the union of every member
//! of a `catch e : A | B` clause. A union that dropped a member is a handler that
//! silently does not catch — again invisible until that class is thrown.
//!
//! Read raw (`emit_ir_raw`) at `-O0`, before the pipeline can merge the blocks the
//! facts live in, and one function at a time (`function_body`) — a line found
//! anywhere in the module may belong to the shared `declare`.

use axle_codegen::OptLevel;

use axle_codegen_lowering::labels;

use super::support::{block_named, emit_ir_raw, function_body, workspace_root};

/// The offset of the first `ret` carrying `value`.
///
/// The *shape* of that return depends on the failure axis its signature
/// carries — `ret i32 7`, or the tagged pair `{ i64 0, i32 7 }` — and which
/// transport a function uses is not what these guards are about. What they ask
/// is that the `finally` ran before the return *and* that the return carries
/// the value the source wrote; a needle pinned to one spelling would go red on
/// the other for a reason that has nothing to do with the fact under test.
fn return_offset(body: &str, value: &str) -> Option<usize> {
    let mut at = 0;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_end();
        let carries = trimmed.ends_with(value) || trimmed.contains(&format!("{value} }}"));
        if trimmed.trim_start().starts_with("ret ") && carries {
            return Some(at);
        }
        at += line.len();
    }
    None
}

/// The blank-line-separated block holding the `ret` that carries `value` — the
/// window [`return_offset`] locates, so a guard on what the block *runs before*
/// the return stops depending on how the return is spelled.
fn block_returning<'a>(body: &'a str, value: &str) -> &'a str {
    let offset = return_offset(body, value)
        .unwrap_or_else(|| panic!("no `ret` in the body carries {value}:\n{body}"));
    let start = body[..offset].rfind("\n\n").map_or(0, |i| i + 2);
    let end = body[offset..]
        .find("\n\n")
        .map_or(body.len(), |i| offset + i);
    &body[start..end]
}

/// A `return` inside the try body, with a side effect in the `finally`.
const RETURN_IN_TRY: &str =
    "tests/samples/compile_pass/control_flow/try_finally_return_in_try.axle";

/// A `return` inside the catch body.
const RETURN_IN_CATCH: &str =
    "tests/samples/compile_pass/control_flow/try_finally_return_in_catch.axle";

/// A `finally` reached from a normal `return` and from an unmatched `throw`.
const BOTH_PATHS: &str = "tests/samples/compile_pass/control_flow/finally_runs_on_both_paths.axle";

/// One clause catching two classes by union.
const MULTI_CATCH: &str =
    "tests/samples/compile_pass/control_flow/try_multi_catch_leaves_an_uncovered_class.axle";
/// The same clause with nothing else to arrive: every class is the clause's.
const MULTI_CATCH_COVERING: &str = "tests/samples/compile_pass/control_flow/try_multi_catch.axle";

/// A `return` inside a try body leaves through its own edge, so the `finally`
/// must be lowered inline on that edge, before the `ret`.
///
/// The `finally` writes `42`; without the inline emission the try body is the
/// `ret` alone and `run`'s body carries no `store i32 42` at all.
#[test]
fn test_return_inside_a_try_runs_the_finally_before_it_leaves() {
    let path = workspace_root().join(RETURN_IN_TRY);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    let run = function_body(&ir, "run");
    let finally = run.find("store i32 42").unwrap_or_else(|| {
        panic!("`run`'s `finally` never wrote 42 — the `return` edge skipped it:\n{run}")
    });
    let ret = return_offset(run, "i32 5")
        .unwrap_or_else(|| panic!("`run` must return the try body's 5:\n{run}"));
    assert!(
        finally < ret,
        "the `finally` must run before the `return` leaves the try:\n{run}"
    );
}

/// A `return` inside a catch body abandons the construct too, so the `finally`
/// runs on that edge before the `ret`.
///
/// Sema folds the `finally`'s `x + 100` to the constant `107` on this edge, so the
/// witness is the semantic outcome, not the arithmetic: `run` stores `107` (the
/// `finally` ran) and returns `7` (the return value was read before it). A
/// `finally` skipped on the catch's `return` edge leaves no `store i32 107` at all
/// — the try-tail stores live in the separate `try.rethrow` block.
///
/// The same body proves the other half: `run` answers its own `Boom`, so nothing
/// leaves it and it must not be declared as a function that carries a failure —
/// a `throw` the body's own clause catches is not an escape, and a seed that
/// read the statement alone would widen this signature and every site's check
/// with it.
#[test]
fn test_return_inside_a_catch_runs_the_finally_before_it_leaves() {
    let path = workspace_root().join(RETURN_IN_CATCH);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    let run = function_body(&ir, "run");
    let declaration = run.lines().next().expect("the body starts at its `define`");
    assert!(
        !declaration.contains("{ i64, i32 }"),
        "`run` answers its own `Boom`, so its signature carries no failure:\n{declaration}"
    );
    let finally = run.find("store i32 107").unwrap_or_else(|| {
        panic!(
            "`run`'s `finally` never ran on the catch's `return` edge — no \
             `store i32 107`:\n{run}"
        )
    });
    let ret = return_offset(run, "i32 7")
        .unwrap_or_else(|| panic!("`run` must return the catch body's 7:\n{run}"));
    assert!(
        finally < ret,
        "the `finally` must run before the `return` leaves the catch, leaving the \
         return value at 7:\n{run}"
    );
}

/// The `finally` runs both on the normal `return` and on the rethrow tail of an
/// exception no clause accepted.
///
/// `step` has no catch, so a `throw` in its try body leaves through the rethrow
/// block, which must lower the `finally` inline before propagating. Asserted on
/// both blocks: the one holding the normal `ret i32 1`, and `try.rethrow`.
#[test]
fn test_finally_runs_on_the_return_and_the_unmatched_throw_exit() {
    let path = workspace_root().join(BOTH_PATHS);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    let step = function_body(&ir, "step");

    let is_finally_add =
        |l: &str| l.contains("add") && l.contains("i32") && l.trim_end().ends_with(", 10");

    let ret_block = block_returning(step, "i32 1");
    assert!(
        ret_block.lines().any(is_finally_add),
        "the `finally` must run before the normal `return 1`:\n{ret_block}"
    );

    let rethrow_block = block_named(step, labels::LL_TRY_RETHROW);
    assert!(
        rethrow_block.lines().any(is_finally_add),
        "the rethrow tail must run the `finally` before propagating the exception:\n{rethrow_block}"
    );
}

/// `catch e : ErrA | ErrB` compiles the dispatch chain to a test of *both* class
/// ids, OR'd — not to a single id that would let one member through unmatched.
///
/// The chain names each operand by its clause and position, so a dropped member
/// shows as the missing `try.dispatch.cmp.0.1` and `try.dispatch.or.0.1`.
#[test]
fn test_a_multi_catch_clause_tests_every_member_id() {
    let path = workspace_root().join(MULTI_CATCH);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    let main = function_body(&ir, "main");

    let first = labels::ll_try_dispatch_cmp_sub(0, 0);
    let second = labels::ll_try_dispatch_cmp_sub(0, 1);
    let union = labels::ll_try_dispatch_or(0, 1);
    assert!(
        main.contains(&first) && main.contains(&second) && main.contains(&union),
        "`ErrA | ErrB` must test both class ids and OR them — one member at \
         least is missing (want `{first}`, `{second}`, `{union}`):\n{main}"
    );
}

/// A clause that covers every class that can arrive is entered without a test:
/// there is nothing to compare, so no class id is read or tested.
#[test]
fn test_a_clause_covering_everything_that_arrives_is_entered_untested() {
    let path = workspace_root().join(MULTI_CATCH_COVERING);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    let main = function_body(&ir, "main");

    assert!(
        !main.contains(&labels::ll_try_dispatch_cmp_sub(0, 0)),
        "no class id is compared when the one clause takes them all:
{main}"
    );
    assert!(
        !main.contains(labels::LL_TRY_RETHROW),
        "and no rethrow tail is emitted:
{main}"
    );
}
