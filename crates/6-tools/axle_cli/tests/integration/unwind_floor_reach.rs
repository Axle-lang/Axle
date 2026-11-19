//! How far down a raising site releases: measured, in the runtime counter.
//!
//! `drop_insertion` bounds what a raising site releases at the innermost
//! enclosing `try`, because the handler still reads everything declared before
//! it. That bound is right only where a clause accepts the class raised. Where
//! none does, the exception leaves the function and the bindings below the
//! floor are released on the way out: before any `finally` for a `try` without
//! one, after the `finally` bodies for one that has them.
//!
//! Read off `--alloc-stats` rather than the IR: the shape survives inlining
//! into one `main`, so an IR-text reading of "which function frees what" has
//! nothing left to name. The counter answers the only question that matters —
//! how many blocks came back.
//!
//! **Buffers, not every release.** The exception object a program raises is
//! allocated through the redirect and released by the runtime, and the report
//! counts both, so a raising program reads one release more than the buffers it
//! freed. Each case states the buffer count it owes, read through
//! [`releases_excluding_exceptions`] so the exception is named where it is taken
//! off, and the pair is what makes the number mean something: the matched and
//! unmatched shapes differ by exactly the buffer the unmatched one releases on
//! its way out.

use axle_common::limits;

use super::alloc_stats::{build_source_and_run, releases_excluding_exceptions, AllocCounter};

/// Exceptions each program below raises: one `boom()` call, once.
const RAISES: u64 = 1;

/// The two shapes, sharing everything but the clause's class.
///
/// The buffer is also named as a whole value (`pinned`), which keeps it on the
/// heap: a buffer only indexed is bump-allocated from the arena, outside a loop
/// or in a loop that rewinds per iteration, and has no release to land on the
/// unwind edge, so the floor under test would have nothing to move. Every
/// program below carries the same alias for the same reason.
///
/// `escapes` raises `Bang` past a clause accepting `clause_class`. With
/// `Bang` the exception is handled in the frame and the buffer is released at
/// the `catch`; with `Other` it leaves, and the release has to ride the unwind
/// edge instead. Either way exactly one buffer is allocated and exactly one
/// must come back.
fn program(clause_class: &str) -> String {
    format!(
        "exception Bang {{ }}\n\
         exception Other {{ }}\n\
         \n\
         fn boom() : void ! Bang {{\n\
         \x20   throw Bang(\"raised\");\n\
         }}\n\
         \n\
         fn escapes() : i32 ! Bang {{\n\
         \x20   let mut seen : i32 = 0;\n\
         \x20   let mut round : i32 = 0;\n\
         \x20   while (round < 1) {{\n\
         \x20       let mut buf : i8[] = new i8[40000];\n\
         \x20       buf[0] = 3 as i8;\n\
         \x20       let pinned : i8[] = buf;\n\
         \x20       try {{\n\
         \x20           boom();\n\
         \x20       }} catch e : {clause_class} {{\n\
         \x20           return buf[0] as i32;\n\
         \x20       }}\n\
         \x20       seen = buf[0] as i32;\n\
         \x20       round = round + 1;\n\
         \x20   }}\n\
         \x20   return seen;\n\
         }}\n\
         \n\
         fn main() : i32 {{\n\
         \x20   try {{\n\
         \x20       return escapes() - 3;\n\
         \x20   }} catch e : Bang {{\n\
         \x20   }}\n\
         \x20   return 0;\n\
         }}\n"
    )
}

/// How many buffers the program handed back: every release but its exception.
fn frees_of(clause_class: &str, tag: &str) -> u64 {
    let (code, report) = build_source_and_run(&program(clause_class), AllocCounter::Counted, tag);
    assert_eq!(
        code,
        Some(0),
        "the program must answer correctly whichever clause it carries — {clause_class}:\n{report}"
    );
    releases_excluding_exceptions(&report, RAISES)
}

/// The buffer a `try` was entered with comes back whether or not the exception
/// raised inside it is one that `try` accepts.
///
/// `catch e : Other` accepts nothing `boom` raises, so the exception leaves
/// `escapes` through the dispatch chain and nothing in that `try` reads `buf`
/// again. Bounded at the `try` regardless, its release was emitted nowhere:
/// the unmatched half released nothing where the matched half released the buffer.
///
/// The pair is the test. A fix that released the buffer on *every* unwind edge
/// would equalise these two and free `buf` under the `catch` that reads it —
/// the use-after-free the floor exists to prevent — so the matched half is
/// asserted at the same number and not merely "at least one".
#[test]
fn test_an_unmatched_exception_releases_what_the_try_was_entered_with() {
    let matched = frees_of("Bang", "unwind_matched");
    let unmatched = frees_of("Other", "unwind_unmatched");

    assert_eq!(
        matched, 1,
        "the matched shape releases its one buffer at the `catch`"
    );
    assert_eq!(
        unmatched, matched,
        "a clause that accepts nothing raised does not keep the buffer alive: \
         the exception leaves the function, and the release rides the edge it \
         leaves by"
    );
}

/// A clause naming a **base** class receives a derived one, so the floor holds
/// and the handler reads a buffer that is still there.
///
/// This is the shape a `catch _` produces — its clause names the root of the
/// hierarchy — and it is why the relation is read off the raised class's
/// `base` chain rather than off a descendant index: that index is stamped
/// after this pass runs, so consulting it answers "a clause accepts only the
/// class it names". Under that answer `buf` is released on the edge into the
/// `catch`, which then reads it and the scope exit releases it again.
///
/// Both halves are asserted. `frees == 1` alone would survive a double release
/// that crashed before the second; the exit code is what says the handler read
/// live storage.
#[test]
fn test_a_clause_on_the_base_class_keeps_the_floor_for_a_derived_raise() {
    let source = "exception Base { }
         exception Derived : Base { }
         
         fn boom() : void ! Derived {
             throw Derived(\"raised\");
         }
         
         fn escapes() : i32 ! Derived {
             let mut seen : i32 = 0;
             let mut round : i32 = 0;
             while (round < 1) {
                 let mut buf : i8[] = new i8[40000];
                 buf[0] = 7 as i8;
                 let pinned : i8[] = buf;
                 try {
                     boom();
                 } catch e : Base {
                     return buf[0] as i32;
                 }
                 seen = buf[0] as i32;
                 round = round + 1;
             }
             return seen;
         }
         
         fn main() : i32 {
             try {
                 return escapes() - 7;
             } catch e : Base {
             }
             return 0;
         }
";
    let (code, report) = build_source_and_run(source, AllocCounter::Counted, "unwind_base_clause");
    assert_eq!(
        code,
        Some(0),
        "the `catch` reads the buffer, so the edge into it must not have released it:
{report}"
    );
    assert_eq!(
        releases_excluding_exceptions(&report, RAISES),
        1,
        "one buffer, released once — at the `catch`'s scope exit and nowhere else:
{report}"
    );
}

/// The same hierarchy with the clause on the **derived** class and the raise
/// on the base: the relation runs one way, so this `try` receives nothing and
/// the buffer rides the unwind edge out.
///
/// It is the companion of the case above, and the pair is what keeps the fix
/// from being "receive everything": a `catch e : Derived` that swallowed a
/// `Base` raise would answer `1` here too, for the wrong reason.
#[test]
fn test_a_clause_on_the_derived_class_does_not_receive_the_base_raise() {
    let source = "exception Base { }
         exception Derived : Base { }
         
         fn boom() : void ! Base {
             throw Base(\"raised\");
         }
         
         fn escapes() : i32 ! Base {
             let mut seen : i32 = 0;
             let mut round : i32 = 0;
             while (round < 1) {
                 let mut buf : i8[] = new i8[40000];
                 buf[0] = 7 as i8;
                 let pinned : i8[] = buf;
                 try {
                     boom();
                 } catch e : Derived {
                     return buf[0] as i32;
                 }
                 seen = buf[0] as i32;
                 round = round + 1;
             }
             return seen;
         }
         
         fn main() : i32 {
             try {
                 return escapes() - 7;
             } catch e : Base {
             }
             return 0;
         }
";
    let (code, report) =
        build_source_and_run(source, AllocCounter::Counted, "unwind_derived_clause");
    assert_eq!(
        code,
        Some(0),
        "the program must answer correctly:
{report}"
    );
    assert_eq!(
        releases_excluding_exceptions(&report, RAISES),
        1,
        "no clause of that `try` accepts a `Base`, so the exception leaves the function and the buffer comes back on the edge it leaves by:
{report}"
    );
}

/// A `finally` keeps the floor for a class no clause accepts, and what the
/// `try` was entered with is released **after** that `finally`, on the path
/// where the exception leaves the frame.
///
/// A `try` carrying a `finally` receives every class, so a raising site releases
/// only what the `try` body declared. The release of the bindings below the
/// floor cannot ride the edge *into* the dispatch chain: the `finally` of the
/// `try` being left runs at the rethrow block that chain ends in, after it, and
/// would read freed storage. The site instead registers that list with the
/// exception, and the rethrow tail that has no scope left to hand the exception
/// to replays it once the `finally` has run.
///
/// The buffer is a **huge** (mmap) one, and that is the assertion's teeth: a
/// release that ran before the `finally` makes it read unmapped pages, so the
/// case faults instead of quietly reading freed storage. The exit code says the
/// `finally` read live storage; `frees == 1` says the release then happened.
#[test]
fn test_a_finally_releases_what_the_try_was_entered_with_after_the_finally() {
    let source = format!(
        "exception Bang {{ }}\n\
         exception Other {{ }}\n\
         \n\
         fn boom() : void ! Bang {{\n\
         \x20   throw Bang(\"raised\");\n\
         }}\n\
         \n\
         fn escapes() : i32 ! Bang {{\n\
         \x20   let mut seen : i32 = 0;\n\
         \x20   let mut round : i32 = 0;\n\
         \x20   while (round < 1) {{\n\
         \x20       let mut buf : i8[] = new i8[{huge}];\n\
         \x20       buf[0] = 5 as i8;\n\
         \x20       let pinned : i8[] = buf;\n\
         \x20       try {{\n\
         \x20           boom();\n\
         \x20       }} catch e : Other {{\n\
         \x20           return 0;\n\
         \x20       }} finally {{\n\
         \x20           buf[1] = buf[0];\n\
         \x20       }}\n\
         \x20       seen = buf[1] as i32;\n\
         \x20       round = round + 1;\n\
         \x20   }}\n\
         \x20   return seen;\n\
         }}\n\
         \n\
         fn main() : i32 {{\n\
         \x20   try {{\n\
         \x20       return escapes() - 5;\n\
         \x20   }} catch e : Bang {{\n\
         \x20   }}\n\
         \x20   return 0;\n\
         }}\n",
        huge = limits::HUGE_PAGE_MIN_BYTES
    );
    let (code, report) = build_source_and_run(&source, AllocCounter::Counted, "unwind_finally");
    assert_eq!(
        code,
        Some(0),
        "the `finally` reads the buffer on the way out, so it must still be \
         there — a fault here is the floor having moved:\n{report}"
    );
    assert_eq!(
        releases_excluding_exceptions(&report, RAISES),
        1,
        "the buffer is released once, after the `finally` and on the path the \
         exception leaves the frame by. A `0` is the leak the exit release exists to \
         close; a fault above is the release having moved before the \
         `finally`:\n{report}"
    );
}
