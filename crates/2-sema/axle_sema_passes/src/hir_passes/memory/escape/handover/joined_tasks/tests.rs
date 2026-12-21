//! Which allocations the joined-launch verdict reaches, read off real
//! front-end output: each case is one source whose object `probe` allocates,
//! and the verdict that allocation carries once the escape row has run.

use axle_hir_core::verdict::{AllocEscape, LaunchJoins};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::tests;

/// A class a task can borrow, and the targets it is launched on.
const PRELUDE: &str = "class Cell { pub(file) n : i32; constructor() { self.n = 0; } }
class Pair { pub(file) cell : Cell; constructor() { self.cell = new Cell(); } }
fn read(c : Cell) : i32 { return c.n; }
fn readOf(p : Pair) : i32 { return p.cell.n; }
fn risky(flag : i32) : i32 ! IllegalStateException {
    if (flag != 0) { throw IllegalStateException(\"flag\"); }
    return 0;
}
";

/// The verdict of the first allocation `probe` makes, of the source `body`
/// placed after [`PRELUDE`].
fn verdict_of_probe(body: &str) -> AllocEscape {
    struct First {
        verdict: Option<AllocEscape>,
    }
    impl HirVisit for First {
        fn visit_expr(&mut self, expr: &HirExpr) {
            // A confined site is rewritten to the stack and keeps its stamp.
            if let HirExprKind::HeapAlloc(alloc) | HirExprKind::StackAlloc(alloc) = &expr.kind {
                self.verdict.get_or_insert(alloc.escape);
            }
            walk_hir_expr(self, expr);
        }
    }
    let source = format!("{PRELUDE}{body}");
    let hir = tests::analyze_code(&source).expect("the fixture compiles");
    let mut first = First { verdict: None };
    first.visit_block(&tests::user_fn(&hir, "probe").body);
    first.verdict.expect("probe allocates an object")
}

/// The verdict of every heap allocation `probe` makes, in source order.
fn verdicts_of_probe(body: &str) -> Vec<AllocEscape> {
    struct Every {
        verdicts: Vec<AllocEscape>,
    }
    impl HirVisit for Every {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::HeapAlloc(alloc) = &expr.kind {
                self.verdicts.push(alloc.escape);
            }
            walk_hir_expr(self, expr);
        }
    }
    let source = format!("{PRELUDE}{body}");
    let hir = tests::analyze_code(&source).expect("the fixture compiles");
    let mut every = Every {
        verdicts: Vec::new(),
    };
    every.visit_block(&tests::user_fn(&hir, "probe").body);
    every.verdicts
}

/// A `?:` of two fresh objects launched on and awaited is the frame's to
/// release, both arms together.
#[test]
fn test_joined_launch_a_ternary_of_objects_awaited_is_the_frames() {
    let verdicts = verdicts_of_probe(
        "fn probe(first : bool) : i32 {
    let c : Cell = first ? new Cell() : new Cell();
    let f : Future<i32> = spawn read(c);
    let r : i32 = await f;
    return r + c.n;
}",
    );
    assert_eq!(verdicts, vec![AllocEscape::EscapesToJoinedTasks; 2]);
}

/// A ternary returned after the join escapes beyond the launch: neither arm is
/// the frame's, because one release cannot serve an arm somebody else takes.
#[test]
fn test_joined_launch_a_ternary_also_returned_leaves_both_escaping() {
    let verdicts = verdicts_of_probe(
        "fn probe(first : bool) : Cell {
    let c : Cell = first ? new Cell() : new Cell();
    let f : Future<i32> = spawn read(c);
    let r : i32 = await f;
    return c;
}",
    );
    assert!(!verdicts.contains(&AllocEscape::EscapesToJoinedTasks));
}

/// An object launched on once and awaited before the body ends is the frame's
/// to release, whatever the frame reads of it in between.
#[test]
fn test_joined_launch_an_awaited_object_named_after_the_launch_is_the_frames() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    let r : i32 = await f;
    return r + c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// Two launches on one object, each awaited, are two obligations the second
/// await does not forgive the first of.
#[test]
fn test_joined_launch_two_launches_each_awaited_is_the_frames() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let a : Future<i32> = spawn read(c);
    let b : Future<i32> = spawn read(c);
    let x : i32 = await a;
    let y : i32 = await b;
    return x + y;
}",
    );
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// A field read of the object is a launch on it.
#[test]
fn test_joined_launch_a_field_argument_names_its_root_object() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let p : Pair = new Pair();
    let f : Future<i32> = spawn read(p.cell);
    let r : i32 = await f;
    return r + p.cell.n;
}",
    );
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// A join on one branch only leaves the other path owing it.
#[test]
fn test_joined_launch_a_join_on_one_branch_leaves_the_object_escaping() {
    let verdict = verdict_of_probe(
        "fn probe(flag : i32) : i32 {
    let c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    if (flag != 0) {
        return await f;
    }
    if (f.isAlive()) {
        return 1;
    }
    return c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// The same shape with the join on both branches is the frame's: the missing
/// join, not the branch, is what the previous case is refused for.
#[test]
fn test_joined_launch_a_join_on_every_branch_is_the_frames() {
    let verdict = verdict_of_probe(
        "fn probe(flag : i32) : i32 {
    let c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    if (flag != 0) {
        return (await f) + 1;
    }
    return (await f) + c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// A loop that launches without joining in its body launches over a running
/// task on its second turn.
#[test]
fn test_joined_launch_a_launch_in_a_loop_without_a_join_leaves_it_escaping() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    var total : i32 = 0;
    var i : i32 = 0;
    while (i < 3) {
        let f : Future<i32> = spawn read(c);
        if (i == 1) {
            total = total + await f;
        }
        i = i + 1;
    }
    return total;
}",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// A loop that joins what it launches, every turn, owes nothing at the end.
#[test]
fn test_joined_launch_a_launch_joined_inside_its_loop_is_the_frames() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    var total : i32 = 0;
    var i : i32 = 0;
    while (i < 3) {
        let f : Future<i32> = spawn read(c);
        total = total + await f;
        i = i + 1;
    }
    return total + c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// A timed wait is not a join: the task may outlive it.
#[test]
fn test_joined_launch_a_timed_wait_is_not_a_join() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    return await f.timeout(50) + c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// An alias the frame launches is a launch the object's own obligations do not
/// cover.
#[test]
fn test_joined_launch_a_launch_through_an_alias_leaves_the_object_escaping() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let d : Cell = c;
    let a : Future<i32> = spawn read(c);
    let b : Future<i32> = spawn read(d);
    return (await a) + (await b);
}",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// An object that also leaves by a `return` has another owner.
#[test]
fn test_joined_launch_an_object_that_is_also_returned_keeps_escaping() {
    let verdict = verdict_of_probe(
        "fn probe() : Cell {
    let c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    let r : i32 = await f;
    return c;
}",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// A future that is rebound may await another launch than the one that
/// opened the obligation.
#[test]
fn test_joined_launch_a_rebound_future_settles_nothing() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    var f : Future<i32> = spawn read(c);
    f = spawn read(new Cell());
    return (await f) + c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// A body with a `try` is not read: the handler's state cannot be seen.
#[test]
fn test_joined_launch_a_body_with_a_try_is_left_alone() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    var r : i32 = 0;
    try {
        r = risky(1);
    } catch e : IllegalStateException {
        r = 1;
    }
    return r + (await f) + c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// An object nothing launches on keeps the verdict it had.
#[test]
fn test_joined_launch_an_object_no_launch_names_is_left_confined() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let d : Cell = new Cell();
    let f : Future<i32> = spawn read(d);
    return (await f) + c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::Confined);
}

/// The `launch_joins` stamp of the local named `name` in `probe`, of the source
/// `body` placed after [`PRELUDE`].
fn launch_joins_of(body: &str, name: &str) -> LaunchJoins {
    let source = format!("{PRELUDE}{body}");
    let hir = tests::analyze_code(&source).expect("the fixture compiles");
    let probe = tests::user_fn(&hir, "probe");
    probe
        .locals
        .iter()
        .find(|local| local.name == name)
        .map(|local| local.launch_joins)
        .expect("probe declares the local")
}

/// A reassigned array a task reads, awaited before the body returns, is a local
/// whose displaced value the frame may release behind the await.
#[test]
fn test_joined_launch_a_reassigned_local_awaited_at_every_exit_is_stamped() {
    let stamp = launch_joins_of(
        "fn sum(xs : i32[]) : i32 { return xs[0]; }
fn probe() : i32 {
    var s : i32[] = [7, 7];
    let f : Future<i32> = spawn sum(s);
    s = [9, 9];
    return await f;
}",
        "s",
    );
    assert_eq!(stamp, LaunchJoins::AwaitedAtEveryNormalExit);
}

/// A body with a `try` is not read, so no displaced value is released behind an
/// await the proof cannot see.
#[test]
fn test_joined_launch_a_reassigned_local_in_a_body_with_a_try_is_not_stamped() {
    let stamp = launch_joins_of(
        "fn sum(xs : i32[]) : i32 { return xs[0]; }
fn probe() : i32 {
    var s : i32[] = [7, 7];
    let f : Future<i32> = spawn sum(s);
    s = [9, 9];
    var r : i32 = 0;
    try {
        r = risky(1);
    } catch e : IllegalStateException {
        r = 1;
    }
    return r + (await f);
}",
        "s",
    );
    assert_eq!(stamp, LaunchJoins::Unproven);
}

/// A local no launch reads has no task to wait for and keeps the default.
#[test]
fn test_joined_launch_a_reassigned_local_no_launch_reads_is_not_stamped() {
    let stamp = launch_joins_of(
        "fn probe() : i32 {
    var s : i32[] = [7, 7];
    s = [9, 9];
    return s[0];
}",
        "s",
    );
    assert_eq!(stamp, LaunchJoins::Unproven);
}
