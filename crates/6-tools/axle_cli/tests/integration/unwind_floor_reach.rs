//! How far down a raising site releases: measured, in the runtime counter.
//!
//! `drop_insertion` bounds what a raising site releases at the innermost
//! enclosing `try`, because the handler still reads everything declared before
//! it. That bound is right only where a clause accepts the class raised. Where
//! none does, the exception leaves the function and the bindings below the
//! floor are released nowhere.
//!
//! Read off `--alloc-stats` rather than the IR: the shape survives inlining
//! into one `main`, so an IR-text reading of "which function frees what" has
//! nothing left to name. The counter answers the only question that matters —
//! how many blocks came back.
//!
//! **Counted, not compared to the allocations.** An exception object is
//! allocated through the redirect and freed by the runtime, which the counter
//! does not see, so `allocs == frees` is meaningless here (the marker sweep's
//! own header names this family). Each case states the buffer count it owes,
//! and the pair is what makes the number mean something: the matched and
//! unmatched shapes differ by exactly the buffer the unmatched one releases on
//! its way out.

use axle_common::abi::alloc_report::FREES;
use axle_common::limits;

use super::alloc_stats::{build_source_and_run, field};

/// The two shapes, sharing everything but the clause's class.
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
         \x20   let mut buf : i8[] = malloc<i8>(32);\n\
         \x20   buf[0] = 3 as i8;\n\
         \x20   try {{\n\
         \x20       boom();\n\
         \x20   }} catch e : {clause_class} {{\n\
         \x20       return buf[0] as i32;\n\
         \x20   }}\n\
         \x20   return buf[0] as i32;\n\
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

/// How many blocks the program handed back.
fn frees_of(clause_class: &str, tag: &str) -> u64 {
    let (code, report) = build_source_and_run(&program(clause_class), true, tag);
    assert_eq!(
        code,
        Some(0),
        "the program must answer correctly whichever clause it carries — {clause_class}:\n{report}"
    );
    field(&report, FREES)
}

/// The buffer a `try` was entered with comes back whether or not the exception
/// raised inside it is one that `try` accepts.
///
/// `catch e : Other` accepts nothing `boom` raises, so the exception leaves
/// `escapes` through the dispatch chain and nothing in that `try` reads `buf`
/// again. Bounded at the `try` regardless, its release was emitted nowhere:
/// the unmatched half measured `frees=0` where the matched half measured 1.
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
             let mut buf : i8[] = malloc<i8>(32);
             buf[0] = 7 as i8;
             try {
                 boom();
             } catch e : Base {
                 return buf[0] as i32;
             }
             return buf[0] as i32;
         }
         
         fn main() : i32 {
             try {
                 return escapes() - 7;
             } catch e : Base {
             }
             return 0;
         }
";
    let (code, report) = build_source_and_run(source, true, "unwind_base_clause");
    assert_eq!(
        code,
        Some(0),
        "the `catch` reads the buffer, so the edge into it must not have          released it:
{report}"
    );
    assert_eq!(
        field(&report, FREES),
        1,
        "one buffer, released once — at the `catch`'s scope exit and nowhere          else:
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
             let mut buf : i8[] = malloc<i8>(32);
             buf[0] = 7 as i8;
             try {
                 boom();
             } catch e : Derived {
                 return buf[0] as i32;
             }
             return buf[0] as i32;
         }
         
         fn main() : i32 {
             try {
                 return escapes() - 7;
             } catch e : Base {
             }
             return 0;
         }
";
    let (code, report) = build_source_and_run(source, true, "unwind_derived_clause");
    assert_eq!(
        code,
        Some(0),
        "the program must answer correctly:
{report}"
    );
    assert_eq!(
        field(&report, FREES),
        1,
        "no clause of that `try` accepts a `Base`, so the exception leaves the          function and the buffer comes back on the edge it leaves by:
{report}"
    );
}

/// A `finally` keeps the floor for a class no clause accepts, and what the
/// `try` was entered with is then released by nobody.
///
/// This pins a **deliberate leak**, which is why it is its own case. A `throw`
/// statement's releases are ordinary statements emitted before it, so they run
/// before the `finally`; releasing `buf` because no clause accepts the class
/// would hand that `finally` freed storage to read. A `try` carrying one
/// therefore receives every class, and the bindings below it stay.
///
/// **The floor is required on the call-site edge too**, and the ordering is
/// what says so: the replayed list rides the edge *into* the dispatch chain,
/// and the `finally` of the `try` being left runs at the rethrow block that
/// chain ends in — after it. Only the finallies of constructs *inside* the
/// target scope are emitted earlier, by the routing itself. Relaxing the
/// verdict for a call site would therefore release `buf` under a `finally`
/// that goes on to read it.
///
/// The buffer is a **huge** (mmap) one, and that is the assertion's teeth: a
/// floor that moved makes the `finally` read unmapped pages, so the case
/// faults instead of quietly reading freed storage. Measured — with the
/// verdict relaxed for the call-site edge this program takes an
/// access violation where it answers `0` here.
///
/// What would close the leak is a release that runs *after* the `finally` on
/// the path where the exception leaves the frame. The rethrow block is shared
/// by every site in the `try` body, so it cannot carry a per-site list; the
/// release has to be reachable per site, which is a different shape of the
/// unwind edge than this compiler emits.
#[test]
fn test_a_finally_keeps_the_floor_for_a_class_no_clause_accepts() {
    let source = format!(
        "exception Bang {{ }}\n\
         exception Other {{ }}\n\
         \n\
         fn boom() : void ! Bang {{\n\
         \x20   throw Bang(\"raised\");\n\
         }}\n\
         \n\
         fn escapes() : i32 ! Bang {{\n\
         \x20   let mut buf : i8[] = malloc<i8>({huge});\n\
         \x20   buf[0] = 5 as i8;\n\
         \x20   try {{\n\
         \x20       boom();\n\
         \x20   }} catch e : Other {{\n\
         \x20       return 0;\n\
         \x20   }} finally {{\n\
         \x20       buf[1] = buf[0];\n\
         \x20   }}\n\
         \x20   return buf[1] as i32;\n\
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
    let (code, report) = build_source_and_run(&source, true, "unwind_finally");
    assert_eq!(
        code,
        Some(0),
        "the `finally` reads the buffer on the way out, so it must still be \
         there — a fault here is the floor having moved:\n{report}"
    );
    assert_eq!(
        field(&report, FREES),
        0,
        "the floor held: with a `finally` in the way the buffer is released \
         nowhere, which is the leak this case pins. A `1` here means the floor \
         moved for the call-site edge, which is the edge the `finally` runs \
         after:\n{report}"
    );
}
