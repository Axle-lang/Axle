//! What an exception caught in the same function releases, read off a program
//! the real front end produced.
//!
//! A `throw` whose `try` is in the same frame does not leave it: the catch runs
//! next, and everything declared before the `try` is still in use. The count
//! below is the observation that separates "released at scope exit" from
//! "released at scope exit and again at the throw" — the second is a double
//! free that an exit code does not always show.
//!
//! The buffers are larger than a frame slot may be and each is also named as a
//! whole value (`let pinned : i64[] = buf;`): a buffer only indexed lives in the
//! frame's arena and has no release to count.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use super::{analyze_code, count_stmts};

/// How many buffer releases the named function's body carries.
fn buffer_releases(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        matches!(
            kind,
            HirStmtKind::FreeArray { .. } | HirStmtKind::DropArray { .. }
        )
    })
}

/// **A `throw` caught in the same frame leaves the locals before the `try`
/// alone.**
///
/// `outer` is read in the catch and after it, so its one release is the scope
/// exit's. A throw releasing every owned local of the frame would free it first.
#[test]
fn test_drop_insertion_throw_caught_in_same_frame_does_not_release_outer_locals() {
    let program = analyze_code(
        "fn keep() : i32 {\n\
             var outer : i64[] = new i64[5000];\n\
             outer[0] = 7;\n\
             let pinned : i64[] = outer;\n\
             try {\n\
                 throw RuntimeException(\"x\");\n\
             } catch e : RuntimeException {\n\
                 outer[1] = 1;\n\
             }\n\
             return outer[0] as i32;\n\
         }\n",
    )
    .expect("the fixture compiles");
    assert_eq!(
        buffer_releases(&program, "keep"),
        1,
        "the scope exit releases `outer`; the throw must not release it too"
    );
}

/// The control: a local the `try` body itself declares **is** released when
/// the throw leaves that body, so the bound is a floor and not a switch that
/// turns every release off.
#[test]
fn test_drop_insertion_throw_caught_in_same_frame_releases_try_body_locals() {
    let program = analyze_code(
        "fn drop_inner() : i32 {\n\
             try {\n\
                 var inner : i64[] = new i64[5000];\n\
                 inner[0] = 1;\n\
                 let pinned : i64[] = inner;\n\
                 throw RuntimeException(\"x\");\n\
             } catch e : RuntimeException {\n\
                 return 3;\n\
             }\n\
             return 0;\n\
         }\n",
    )
    .expect("the fixture compiles");
    assert!(
        buffer_releases(&program, "drop_inner") >= 1,
        "the throw leaves `inner`'s block, so it releases `inner`"
    );
}

/// How many `throw` statements of the named function carry a withheld list.
fn throws_owing_a_withheld_release(program: &HirProgram, function: &str) -> usize {
    count_stmts(
        program,
        function,
        |kind| matches!(kind, HirStmtKind::Throw(throw) if !throw.withheld.is_empty()),
    )
}

/// **A `throw` under a `finally` owes the locals declared before the `try`.**
///
/// The `finally` may read `outer`, so no statement ahead of the `throw` can
/// release it. The exception leaves the frame after the `finally`, and without
/// a list on the `throw` nothing releases `outer` on that path.
#[test]
fn test_drop_insertion_throw_past_a_finally_carries_the_locals_before_the_try() {
    let program = analyze_code(
        "fn leave() : i32 ! RuntimeException {\n\
             var outer : i64[] = new i64[5000];\n\
             outer[0] = 7;\n\
             let pinned : i64[] = outer;\n\
             try {\n\
                 throw RuntimeException(\"x\");\n\
             } finally {\n\
                 outer[1] = 1;\n\
             }\n\
             return outer[0] as i32;\n\
         }\n",
    )
    .expect("the fixture compiles");
    assert_eq!(throws_owing_a_withheld_release(&program, "leave"), 1);
    assert_eq!(
        buffer_releases(&program, "leave"),
        1,
        "the scope exit releases `outer`; no statement ahead of the throw may"
    );
}

/// The control: with no `try` around it the `throw` releases the whole frame
/// itself, and a list on top of that would release `outer` twice.
#[test]
fn test_drop_insertion_throw_outside_any_try_withholds_nothing() {
    let program = analyze_code(
        "fn leave() : i32 ! RuntimeException {\n\
             var outer : i64[] = new i64[5000];\n\
             outer[0] = 7;\n\
             let pinned : i64[] = outer;\n\
             throw RuntimeException(\"x\");\n\
         }\n",
    )
    .expect("the fixture compiles");
    assert_eq!(throws_owing_a_withheld_release(&program, "leave"), 0);
}
