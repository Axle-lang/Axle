//! The release of a launch's result read back off real programs, for every shape
//! an entry may return and every way it may have come by the value.

use axle_hir_core::verdict::{
    DiscardedRelease, HandedRelease, SlotDropKind, SpawnResult, ValueRelease,
};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::error::ErrorCode;
use crate::tests;

/// The types and the entries the programs below launch.
const ENTRIES: &str = r#"use std::concurrent::AtomicI32;
use std::concurrent::Thread;
use std::lang::IllegalStateException;

trait Job { fn run(self) : i32; }
class Box : Job {
    pub(file) v : i32;
    Box(v : i32) { self.v = v; }
    drop() { println("box"); }
    pub fn run(self) : i32 { return self.v; }
}
class Holder {
    pub(file) b : Box;
    Holder(own b : Box) { self.b = b; }
}
struct Pair { b : Box }

fn fresh(v : i32) : Box { return new Box(v); }
fn forward(own b : Box) : Box { return b; }
fn forwardTwice(own b : Box) : Box { return forward(own b); }
fn forwardOrMake(own b : Box, keep : i32) : Box {
    if (keep > 0) { return b; }
    return new Box(keep);
}
fn forwardAfterAWait(own b : Box) : Box { sleep(1); return b; }
fn partOf(h : Holder) : Box { return h.b; }
fn forwardOrPart(own b : Box, h : Holder, keep : i32) : Box {
    if (keep > 0) { return b; }
    return h.b;
}
fn numbers(v : i32) : i32[] { return [v, v + 1]; }
fn sameNumbers(a : i32[]) : i32[] { return a; }
fn forwardNumbers(own a : i32[]) : i32[] { return a; }
fn text(v : i32) : string { return "text ${v}"; }
fn pair(v : i32) : Pair { return Pair { b: new Box(v) }; }
fn counter() : AtomicI32 { return new AtomicI32(0); }
fn job(v : i32) : Job { return new Box(v); }
fn forwardJob(own j : Job) : Job { return j; }
fn number(v : i32) : i32 { return v; }
"#;

/// What becomes of the value of the one launch in `start`.
struct LaunchResults {
    found: Vec<SpawnResult>,
}

impl LaunchResults {
    fn in_start(program: &HirProgram) -> Vec<SpawnResult> {
        let mut results = LaunchResults { found: Vec::new() };
        results.visit_block(&tests::user_fn(program, "start").body);
        results.found
    }
}

impl HirVisit for LaunchResults {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            self.found.push(spawn.result.clone());
        }
        walk_hir_expr(self, expr);
    }
}

/// The result of the launch `body` makes, `body` being the text of `start`.
fn result_of(body: &str) -> SpawnResult {
    let source =
        format!("{ENTRIES}fn start() : i32 ! IllegalStateException {{ {body} return 0; }}\n");
    let program = tests::analyze_code(&source)
        .unwrap_or_else(|errors| panic!("`{body}` compiles: {errors:?}"));
    let mut results = LaunchResults::in_start(&program);
    assert_eq!(results.len(), 1, "`{body}` makes one launch");
    results.remove(0)
}

/// The release a thread running `entry` owes what `entry` returned.
fn thread_release(entry: &str) -> Option<DiscardedRelease> {
    match result_of(&format!("var t = Thread::run({entry}); t.join();")) {
        SpawnResult::Discarded(release) => release,
        handed @ SpawnResult::Handed { .. } => panic!("a thread hands nothing on: {handed:?}"),
    }
}

/// The release the runtime owes the value of `call`, launched and never awaited.
fn task_release(call: &str) -> Option<ValueRelease> {
    match result_of(&format!("let f = spawn {call};")) {
        SpawnResult::Handed { unclaimed } => unclaimed,
        discarded @ SpawnResult::Discarded(_) => panic!("a task hands its value on: {discarded:?}"),
    }
}

/// An object is the worker's whether the entry made it or was given it.
#[test]
fn test_thread_object_is_released_however_the_entry_came_by_it() {
    for entry in [
        "fresh, 3",
        "forward, new Box(3)",
        "forwardTwice, new Box(3)",
        "forwardOrMake, new Box(3), 1",
    ] {
        let release = thread_release(entry);
        assert!(
            matches!(
                release,
                Some(DiscardedRelease::Slot(SlotDropKind::Owned(Some(_))))
            ),
            "{entry}: {release:?}"
        );
    }
}

/// Each shape no runtime primitive names gets the walk of its own.
#[test]
fn test_thread_shape_without_a_primitive_is_walked() {
    let walk_of = |entry| match thread_release(entry) {
        Some(DiscardedRelease::Walked(walk)) => walk,
        other => panic!("{entry} is walked: {other:?}"),
    };
    assert!(matches!(walk_of("numbers, 1"), HandedRelease::Array(_)));
    assert!(matches!(walk_of("pair, 1"), HandedRelease::Struct(_)));
    assert!(matches!(walk_of("counter"), HandedRelease::Handle(_)));
    assert!(matches!(walk_of("job, 1"), HandedRelease::Trait(_)));
    assert!(matches!(
        walk_of("forwardJob, new Box(1)"),
        HandedRelease::Trait(_)
    ));
}

#[test]
fn test_thread_text_is_released_and_a_number_is_not() {
    assert_eq!(
        thread_release("text, 1"),
        Some(DiscardedRelease::Slot(SlotDropKind::String))
    );
    assert_eq!(thread_release("number, 1"), None);
}

/// Storage the launching frame still owns is never the worker's.
#[test]
fn test_thread_result_that_may_be_the_frames_is_left_alone() {
    let result = result_of(
        "var a : i32[] = [1, 2]; var t = Thread::run(sameNumbers, a); t.join(); println(a[0]);",
    );
    assert_eq!(result, SpawnResult::Discarded(None));
}

/// A borrowed object handed back is refused before any release is decided.
#[test]
fn test_entry_handing_back_a_borrowed_object_is_refused() {
    let source = format!("{ENTRIES}fn same(b : Box) : Box {{ return b; }}\n");
    let errors = tests::analyze_code(&source).expect_err("a returned borrow is refused");
    assert!(
        errors.iter().any(|error| error.code == ErrorCode::E0513),
        "{errors:?}"
    );
}

/// The value of a task nobody awaits is the runtime's, an object the task was
/// given and hands back like one it made, and a task that waited like one that
/// did not.
#[test]
fn test_unclaimed_object_is_released_however_the_task_came_by_it() {
    for call in [
        "fresh(3)",
        "forward(new Box(3))",
        "forwardTwice(new Box(3))",
        "forwardOrMake(new Box(3), 0)",
        "forwardAfterAWait(new Box(3))",
    ] {
        let release = task_release(call);
        assert!(
            matches!(
                release,
                Some(ValueRelease::Slot(SlotDropKind::Owned(Some(_))))
            ),
            "{call}: {release:?}"
        );
    }
}

#[test]
fn test_unclaimed_array_is_released_made_or_handed_back() {
    for call in ["numbers(1)", "forwardNumbers([1, 2])"] {
        let release = task_release(call);
        assert!(
            matches!(release, Some(ValueRelease::Array(_))),
            "{call}: {release:?}"
        );
    }
}

/// One path that may return a part of a lent object withdraws the release of
/// every path.
#[test]
fn test_unclaimed_part_of_a_lent_object_is_left_to_its_holder() {
    for call in ["partOf(h)", "forwardOrPart(new Box(2), h, 1)"] {
        let result = result_of(&format!(
            "let h = new Holder(new Box(1)); let f = spawn {call}; let b = await f; println(b.v);"
        ));
        assert_eq!(result, SpawnResult::Handed { unclaimed: None }, "{call}");
    }
}

/// The runtime has no release for these: a leak, and never a release through a
/// primitive of another shape.
#[test]
fn test_unclaimed_shape_without_a_primitive_is_left_alone() {
    for call in ["pair(1)", "counter()", "job(1)", "forwardJob(new Box(1))"] {
        assert_eq!(task_release(call), None, "{call}");
    }
}
