//! Which allocations the joined-launch verdict reaches, read off real
//! front-end output: each case is one source whose object `probe` allocates,
//! and the verdict that allocation carries once the escape row has run.

use axle_hir_core::naming;
use axle_hir_core::verdict::{AllocEscape, LaunchJoins};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirLocal;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::tests;

/// A class a task can borrow, and the targets it is launched on.
const PRELUDE: &str = "class Cell { pub(file) n : i32; Cell() { self.n = 0; } }
class Pair { pub(file) cell : Cell; Pair() { self.cell = new Cell(); } }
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

/// A launch awaited in the expression that makes it has ended when the statement
/// has, so the object is the frame's however many times it is lent this way.
#[test]
fn test_joined_launch_awaited_on_the_spot_twice_is_the_frames() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let x : i32 = await spawn read(c);
    let y : i32 = await spawn read(c);
    return x + y + c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// A wait that expires raises out of the body, and a raise releases nothing: past the
/// wait, the task has ended.
#[test]
fn test_joined_launch_bounded_on_the_spot_is_the_frames() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let x : i32 = await (spawn read(c)).timeout(5);
    return x + c.n;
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

/// A timed wait joins its task whenever control goes past it.
#[test]
fn test_joined_launch_a_timed_wait_nobody_catches_is_a_join() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    return await f.timeout(50) + c.n;
}",
    );
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// Each body waits with a deadline under a `try`, and goes on after it expires.
#[test]
fn test_joined_launch_an_expiry_caught_in_the_scope_of_the_object_leaves_it_escaping() {
    let on_the_spot = "try { return await (spawn read(c)).timeout(5); }
    catch e : TimeoutException { return c.n; }";
    let by_its_future = "let f : Future<i32> = spawn read(c);
    try { return await f.timeout(5); }
    catch e : TimeoutException { return c.n; }";
    let by_an_outer_handler = "try {
        try { return await (spawn read(c)).timeout(5); }
        catch e : IllegalStateException { return 1; }
    } catch e : TimeoutException { return c.n; }";
    let beside_another_wait =
        "try { return await (spawn read(c)).timeout(5) + await spawn read(c); }
    catch e : TimeoutException { return c.n; }";
    let in_a_loop = "while (c.n < 3) {
        try { let r : i32 = await (spawn read(c)).timeout(5); }
        catch e : TimeoutException { continue; }
    }
    return c.n;";
    for wait in [
        on_the_spot,
        by_its_future,
        by_an_outer_handler,
        beside_another_wait,
        in_a_loop,
    ] {
        let verdict = verdict_of_probe(&format!(
            "use std::lang::TimeoutException;
fn probe() : i32 {{
    let c : Cell = new Cell();
    {wait}
}}"
        ));
        assert_eq!(verdict, AllocEscape::Escapes, "{wait}");
    }
}

/// The object is as old as the `try`: the handler is out of its scope, so no exit past the
/// expiry releases it.
#[test]
fn test_joined_launch_an_expiry_that_ends_the_scope_of_the_object_is_the_frames() {
    let on_the_spot = "return await (spawn read(c)).timeout(5);";
    let by_its_future = "let f : Future<i32> = spawn read(c);
        return await f.timeout(5) + c.n;";
    let under_an_inner_block = "{ return await (spawn read(c)).timeout(5) + c.n; }";
    for wait in [on_the_spot, by_its_future, under_an_inner_block] {
        let verdict = verdict_of_probe(&format!(
            "use std::lang::TimeoutException;
fn probe() : i32 {{
    try {{
        let c : Cell = new Cell();
        {wait}
    }} catch e : TimeoutException {{ return 0; }}
}}"
        ));
        assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks, "{wait}");
    }
}

/// One handler, two objects: the one it still sees keeps escaping. An object of the `try`
/// lent to the same task escapes with it, since that task is still pending there.
#[test]
fn test_joined_launch_an_expiry_judges_each_object_by_its_own_scope() {
    let apart = "await (spawn read(outer)).timeout(5) + await (spawn read(inner)).timeout(5)";
    let together = "await (spawn both(outer, inner)).timeout(5)";
    let cases = [
        (
            apart,
            [AllocEscape::Escapes, AllocEscape::EscapesToJoinedTasks],
        ),
        (together, [AllocEscape::Escapes, AllocEscape::Escapes]),
    ];
    for (waits, expected) in cases {
        let verdicts = verdicts_of_probe(&format!(
            "use std::lang::TimeoutException;
fn both(a : Cell, b : Cell) : i32 {{ return a.n + b.n; }}
fn probe() : i32 {{
    let outer : Cell = new Cell();
    try {{
        let inner : Cell = new Cell();
        return {waits};
    }} catch e : TimeoutException {{ return outer.n; }}
}}"
        ));
        assert_eq!(verdicts, expected, "{waits}");
    }
}

/// A rebound local may have displaced an object that is kept beyond its scope, so the end
/// of that scope proves nothing.
#[test]
fn test_joined_launch_an_expiry_leaves_a_reassigned_local_of_the_try_escaping() {
    let verdicts = verdicts_of_probe(
        "use std::lang::TimeoutException;
fn probe() : i32 {
    try {
        var c : Cell = new Cell();
        let r : i32 = await (spawn read(c)).timeout(5);
        c = new Cell();
        return r + c.n;
    } catch e : TimeoutException { return 0; }
}",
    );
    assert_eq!(verdicts, [AllocEscape::Escapes; 2]);
}

/// An object made in the arguments has no name yet, and its result is a part of it: it is
/// the frame's whether the expiry is caught or not.
#[test]
fn test_joined_launch_an_object_made_for_a_timed_wait_is_the_frames() {
    let wait = "let n : Cell = await (spawn part(new Pair())).timeout(5);
    return n.n;";
    let bodies = [
        wait.to_string(),
        format!("try {{ {wait} }} catch e : TimeoutException {{ return 0; }}"),
        format!("while (true) {{ try {{ {wait} }} catch e : TimeoutException {{ continue; }} }} return 0;"),
    ];
    for body in bodies {
        let verdict = verdict_of_probe(&format!(
            "use std::lang::TimeoutException;
fn part(p : Pair) : Cell {{ return p.cell; }}
fn probe() : i32 {{ {body} }}"
        ));
        assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks, "{body}");
    }
}

/// A task launched in the arm of a value counts like one a statement launches: the object is
/// the frame's only when the arm awaits it on each of its paths.
#[test]
fn test_joined_launch_a_block_read_as_a_value_answers_for_its_tasks() {
    let left_running = "let f : Future<i32> = spawn read(c); let up : bool = f.isAlive(); 1;";
    let left_two_blocks_down = "let inner : i32 = match (flag) { 1 => 0, _ => {
                let f : Future<i32> = spawn read(c); let up : bool = f.isAlive(); 1;
            } }; inner;";
    let awaited = "let f : Future<i32> = spawn read(c); await f;";
    let awaited_with_a_deadline = "let f : Future<i32> = spawn read(c); await f.timeout(5);";
    let cases = [
        (left_running, AllocEscape::Escapes),
        (left_two_blocks_down, AllocEscape::Escapes),
        (awaited, AllocEscape::EscapesToJoinedTasks),
        (awaited_with_a_deadline, AllocEscape::EscapesToJoinedTasks),
    ];
    for (arm, expected) in cases {
        let verdict = verdict_of_probe(&format!(
            "fn probe(flag : i32) : i32 {{
    let c : Cell = new Cell();
    let r : i32 = match (flag) {{ 0 => 0, _ => {{ {arm} }} }};
    return r + c.n;
}}"
        ));
        assert_eq!(verdict, expected, "{arm}");
    }
}

/// A raise may leave a block between its launch and its wait: the handler finds the task
/// running on an object it still sees.
#[test]
fn test_joined_launch_a_raise_out_of_a_block_read_as_a_value_leaves_the_object_escaping() {
    let verdict = verdict_of_probe(
        "fn probe(flag : i32) : i32 {
    let c : Cell = new Cell();
    try {
        let r : i32 = match (flag) { 0 => 0, _ => {
            let f : Future<i32> = spawn read(c);
            let raised : i32 = risky(flag);
            await f;
        } };
        return r;
    } catch e : IllegalStateException { return c.n; }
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

/// The verdict of the object of `probe`, launched on before a `try` whose block
/// is `protected` and whose handler is `handler`. Both read the object, or its
/// launch would be its last use and hand it to the task.
fn verdict_around_a_try(protected: &str, handler: &str) -> AllocEscape {
    verdict_of_probe(&format!(
        "fn probe() : i32 {{
    let c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    try {{
        {protected}
    }} catch e : IllegalStateException {{
        {handler}
    }}
}}"
    ))
}

/// An `await` that raises has seen its task end, so the handler owes nothing.
#[test]
fn test_joined_launch_an_await_that_raises_into_a_handler_is_a_join() {
    let verdict = verdict_around_a_try("return (await f) + c.n;", "return c.n;");
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// A raise ahead of the await reaches the handler with the task running: the
/// object is the frame's only when the handler awaits it too.
#[test]
fn test_joined_launch_a_raise_ahead_of_the_await_leaves_the_task_to_the_handler() {
    for protected in [
        "let r : i32 = risky(1); return r + (await f) + c.n;",
        "return risky(1) + (await f) + c.n;",
    ] {
        assert_eq!(
            verdict_around_a_try(protected, "return c.n;"),
            AllocEscape::Escapes,
            "{protected}"
        );
        assert_eq!(
            verdict_around_a_try(protected, "return (await f) + c.n;"),
            AllocEscape::EscapesToJoinedTasks,
            "{protected}"
        );
    }
}

/// A launch refused inside the `try` left no task behind.
#[test]
fn test_joined_launch_inside_a_try_awaited_there_is_the_frames() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    try {
        let f : Future<i32> = spawn read(c);
        return await f;
    } catch e : IllegalStateException {
        return c.n;
    }
}",
    );
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// A launch inside the `try` that a later raise leaves running is not the
/// frame's: no name in the handler can wait for it.
#[test]
fn test_joined_launch_inside_a_try_left_by_a_raise_keeps_escaping() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    try {
        let f : Future<i32> = spawn read(c);
        let r : i32 = risky(1);
        return r + await f;
    } catch e : IllegalStateException {
        return c.n;
    }
}",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// A `throw` written in the block reaches the handler like a call that raises.
#[test]
fn test_joined_launch_a_throw_ahead_of_the_await_keeps_escaping() {
    let verdict = verdict_around_a_try(
        "if (c.n == 0) { throw IllegalStateException(\"early\"); } return await f;",
        "return 1;",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// An inner handler that ends the wait does not speak for the outer one, which
/// may be the one the raise reaches.
#[test]
fn test_joined_launch_a_raise_past_an_inner_handler_keeps_escaping() {
    let verdict = verdict_around_a_try(
        "try { return risky(1) + await f; } catch e : IllegalStateException { return await f; }",
        "return 1;",
    );
    assert_eq!(verdict, AllocEscape::Escapes);
}

/// A `try` that has nothing to do with the task settles nothing and hides
/// nothing.
#[test]
fn test_joined_launch_a_try_between_the_launch_and_its_await_is_the_frames() {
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
    assert_eq!(verdict, AllocEscape::EscapesToJoinedTasks);
}

/// A `finally` runs on paths the graph has no edge for, so the body is left
/// alone.
#[test]
fn test_joined_launch_a_body_with_a_finally_is_left_alone() {
    let verdict = verdict_of_probe(
        "fn probe() : i32 {
    let c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    var r : i32 = 0;
    try {
        r = risky(1);
    } catch e : IllegalStateException {
        r = 1;
    } finally {
        r = r + 1;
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

/// A `try` between the launch and its await changes nothing for a displaced
/// value: the await still comes before every exit.
#[test]
fn test_joined_launch_a_reassigned_local_awaited_after_a_try_is_stamped() {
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
    assert_eq!(stamp, LaunchJoins::AwaitedAtEveryNormalExit);
}

/// A local rebound after its task is awaited: both objects it holds over the
/// body are the frame's, since one release serves the name.
#[test]
fn test_joined_launch_every_object_of_a_reassigned_local_is_the_frames() {
    let verdicts = verdicts_of_probe(
        "fn probe() : i32 {
    var c : Cell = new Cell();
    let f : Future<i32> = spawn read(c);
    let r : i32 = await f;
    c = new Cell();
    return r + c.n;
}",
    );
    assert_eq!(verdicts, vec![AllocEscape::EscapesToJoinedTasks; 2]);
}

/// One object of a reassigned local is also returned, so none is the frame's:
/// the release of the name could not tell which it holds.
#[test]
fn test_joined_launch_a_reassigned_local_also_returned_keeps_every_object_escaping() {
    let verdicts = verdicts_of_probe(
        "fn probe() : Cell {
    var c : Cell = new Cell();
    let r : i32 = await spawn read(c);
    c = new Cell();
    return c;
}",
    );
    assert!(!verdicts.contains(&AllocEscape::EscapesToJoinedTasks));
}

/// A reassigned local whose task is awaited with a deadline nobody catches: every object it
/// holds is the frame's past the wait.
#[test]
fn test_joined_launch_a_reassigned_local_bounded_by_a_deadline_is_the_frames() {
    let verdicts = verdicts_of_probe(
        "fn probe() : i32 {
    var c : Cell = new Cell();
    let r : i32 = await (spawn read(c)).timeout(5);
    c = new Cell();
    return r + c.n;
}",
    );
    assert_eq!(verdicts, vec![AllocEscape::EscapesToJoinedTasks; 2]);
}

/// The object is launched on through a second name the proof does not follow:
/// the reassigned local keeps every object escaping.
#[test]
fn test_joined_launch_a_reassigned_local_launched_through_an_alias_keeps_escaping() {
    let verdicts = verdicts_of_probe(
        "fn probe() : i32 {
    var c : Cell = new Cell();
    let other : Cell = c;
    let f : Future<i32> = spawn read(other);
    let r : i32 = await spawn read(c);
    c = new Cell();
    return r + c.n + await f;
}",
    );
    assert!(!verdicts.contains(&AllocEscape::EscapesToJoinedTasks));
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

/// The targets a stdlib handle is lent to.
const COUNTERS: &str = "use std::concurrent::AtomicI32;
fn bump(a : AtomicI32) : i32 { return a.incrementAndGet(); }
fn slowBump(a : AtomicI32) : i32 { sleep(1); return a.incrementAndGet(); }
";

/// [`closes_in`] for the body of `probe`.
fn closes_in_probe(body: &str) -> usize {
    closes_in("probe", body)
}

/// How many times the function `name` closes a stdlib handle at a normal exit.
fn closes_in(name: &str, body: &str) -> usize {
    #[derive(Default)]
    struct Closes {
        count: usize,
    }
    impl HirVisit for Closes {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if matches!(stmt.kind, HirStmtKind::CloseStdlibHandle { .. }) {
                self.count += 1;
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let source = format!("{COUNTERS}{PRELUDE}{body}");
    let hir = tests::analyze_code(&source).expect("the fixture compiles");
    let mut closes = Closes::default();
    closes.visit_block(&tests::user_fn(&hir, name).body);
    closes.count
}

/// A stdlib handle lent to a task the frame awaits is the frame's to close.
#[test]
fn test_joined_launch_an_awaited_handle_is_closed_by_the_frame() {
    let closes = closes_in_probe(
        "fn probe() : i32 {
    let a : AtomicI32 = new AtomicI32(0);
    let f : Future<i32> = spawn bump(a);
    let g : i32 = await spawn bump(a);
    return g + (await f);
}",
    );
    assert_eq!(closes, 1);
}

/// A handle whose task may outlive the frame is left open: closing it would pull
/// the slot from under the task.
#[test]
fn test_joined_launch_a_handle_of_an_unawaited_task_is_left_open() {
    let closes = closes_in_probe(
        "fn probe() : i32 {
    let a : AtomicI32 = new AtomicI32(0);
    spawn bump(a);
    return 0;
}",
    );
    assert_eq!(closes, 0);
}

/// A second name of the handle may be launched on, and its task is not among the
/// ones the proof counts.
#[test]
fn test_joined_launch_a_handle_with_two_names_is_left_open() {
    let closes = closes_in_probe(
        "fn probe() : i32 {
    let a : AtomicI32 = new AtomicI32(0);
    let b : AtomicI32 = a;
    let f : Future<i32> = spawn bump(a);
    spawn bump(b);
    return await f;
}",
    );
    assert_eq!(closes, 0);
}

/// A launched body that waits runs as a machine, and closes the handle it lent
/// to a task as any other body does.
#[test]
fn test_joined_launch_a_machine_closes_the_handle_it_lent() {
    let closes = closes_in(
        "probe$machine",
        "fn probe() : i32 {
    sleep(1);
    let a : AtomicI32 = new AtomicI32(0);
    let f : Future<i32> = spawn slowBump(a);
    return await f;
}
fn launches() : i32 { return await spawn probe(); }",
    );
    assert_eq!(closes, 1);
}

/// A machine releases the object it lent at its own exits, and never from the
/// teardown of its frame, which runs on a raise while the task still reads it.
#[test]
fn test_joined_launch_a_machine_keeps_a_lent_object_out_of_its_teardown() {
    let source = format!(
        "{PRELUDE}fn slowRead(c : Cell) : i32 {{ sleep(1); return c.n; }}
fn probe() : i32 {{
    sleep(1);
    let c : Cell = new Cell();
    let f : Future<i32> = spawn slowRead(c);
    let r : i32 = await f;
    return r + c.n;
}}
fn launches() : i32 {{ return await spawn probe(); }}"
    );
    let hir = tests::analyze_code(&source).expect("the fixture compiles");
    let machine = tests::user_fn(&hir, "probe$machine");
    assert!(format!("{:?}", machine.body).contains("DropOwnedObject"));
    assert!(machine.frame_drops.is_empty());
}

/// What the walk of the exits is told of an array, which no allocation verdict covers: the
/// stamp of `xs`, which `probe` makes, lends to a task and reads again.
fn stamp_of_a_lent_array(body: &str) -> LaunchJoins {
    let source = format!(
        "use std::lang::TimeoutException;
fn make(n : i32) : i32[] {{ let a : i32[] = new i32[8]; a[0] = n; return a; }}
fn first(xs : i32[]) : i32 {{ return xs[0]; }}
fn same(xs : i32[]) : i32[] {{ return xs; }}
fn plus(n : i32) : i32 {{ return n + 1; }}
fn probe(flag : i32) : i32 ! IllegalStateException {{
    let xs : i32[] = make(flag);
    {body}
}}"
    );
    launch_joins_of(&source, "xs")
}

/// A raise between the launch and its wait finds the task reading the array; one behind the
/// wait finds none, and keeps its release.
#[test]
fn test_joined_launch_an_array_is_kept_from_a_raise_only_while_its_task_runs() {
    let ahead = "let f : Future<i32> = spawn first(xs);
    let k : i32 = risky(flag);
    let r : i32 = await f;
    return r + k + xs[0];";
    let behind = "let f : Future<i32> = spawn first(xs);
    let r : i32 = await f;
    let k : i32 = risky(flag);
    return r + k + xs[0];";
    let on_the_spot = "let r : i32 = await spawn first(xs);
    return r + risky(flag) + xs[0];";
    let cases = [
        (ahead, LaunchJoins::AwaitedAtEveryNormalExit),
        (behind, LaunchJoins::Unproven),
        (on_the_spot, LaunchJoins::Unproven),
    ];
    for (body, expected) in cases {
        assert_eq!(stamp_of_a_lent_array(body), expected, "{body}");
    }
}

/// A wait that expires raises with the task running, whatever names the array: itself, a
/// second name, or what a call handed back of it.
#[test]
fn test_joined_launch_an_array_lent_to_a_timed_wait_is_kept_from_the_expiry() {
    let itself = "return await (spawn first(xs)).timeout(5) + xs[0];";
    let by_its_future = "let f : Future<i32> = spawn first(xs);
    return await f.timeout(5) + xs[0];";
    let by_a_second_name = "let ys : i32[] = xs;
    return await (spawn first(ys)).timeout(5) + xs[0];";
    let through_a_call = "let ys : i32[] = same(xs);
    return await (spawn first(ys)).timeout(5) + xs[0];";
    let two_names_away = "let ys : i32[] = xs;
    let zs : i32[] = ys;
    return await (spawn first(zs)).timeout(5) + xs[0];";
    for body in [
        itself,
        by_its_future,
        by_a_second_name,
        through_a_call,
        two_names_away,
    ] {
        let stamp = stamp_of_a_lent_array(body);
        assert_eq!(stamp, LaunchJoins::AwaitedAtEveryNormalExit, "{body}");
    }
}

/// The frame goes on from an expiry with the array in scope: no exit may release it. An
/// expiry that leaves the frame, or the scope of the array, is the case above.
#[test]
fn test_joined_launch_an_array_read_past_an_expiry_is_released_nowhere() {
    let around_the_wait = "try { return await (spawn first(xs)).timeout(5); }
    catch e : TimeoutException { }
    return xs[0];";
    let around_a_named_wait = "let f : Future<i32> = spawn first(xs);
    try { return await f.timeout(5); } catch e : TimeoutException { return xs[0]; }";
    for body in [around_the_wait, around_a_named_wait] {
        let stamp = stamp_of_a_lent_array(body);
        assert_eq!(stamp, LaunchJoins::MayOutliveTheFrame, "{body}");
    }
}

/// The graph describes no `defer`, so the engine refuses the body: with no flow to ask, the
/// array is kept from every exit a task may still run at.
#[test]
fn test_joined_launch_an_array_in_a_body_the_engine_refuses_is_kept_from_a_raise() {
    let awaited = "defer println(\"left\");
    let r : i32 = await spawn first(xs);
    return r + xs[0];";
    let with_a_deadline = "defer println(\"left\");
    return await (spawn first(xs)).timeout(5) + xs[0];";
    let cases = [
        (awaited, LaunchJoins::AwaitedAtEveryNormalExit),
        (with_a_deadline, LaunchJoins::MayOutliveTheFrame),
    ];
    for (body, expected) in cases {
        assert_eq!(stamp_of_a_lent_array(body), expected, "{body}");
    }
}

/// A number read out of the array is copied to the task, which holds nothing of it.
#[test]
fn test_joined_launch_an_element_copied_to_a_timed_wait_leaves_the_array_alone() {
    let stamp = stamp_of_a_lent_array(
        "let sum : i32 = await (spawn plus(xs[0])).timeout(5);
    return sum + xs[0];",
    );
    assert_eq!(stamp, LaunchJoins::Unproven);
}

/// The names given to what is made in the arguments of a timed wait: each is lent to the
/// task, whatever makes the value.
#[test]
fn test_joined_launch_every_value_made_for_a_timed_wait_is_kept_from_the_expiry() {
    let made = [
        "part(new Pair())",
        "part(build())",
        "part(flag == 0 ? build() : build())",
        "head([new Cell(), new Cell()])",
        "head(several())",
    ];
    for call in made {
        let source = format!(
            "{PRELUDE}use std::lang::TimeoutException;
fn build() : Pair {{ return new Pair(); }}
fn several() : Cell[] {{ return [new Cell(), new Cell()]; }}
fn part(given : Pair) : Cell {{ return given.cell; }}
fn head(given : Cell[]) : Cell {{ return given[0]; }}
fn probe(flag : i32) : i32 {{
    let r : Cell = await (spawn {call}).timeout(5);
    return r.n;
}}"
        );
        let hir = tests::analyze_code(&source).expect("the fixture compiles");
        let locals = &tests::user_fn(&hir, "probe").locals;
        let is_an_argument =
            |local: &&HirLocal| local.name.starts_with(naming::OWN_ARGUMENT_TEMP_PREFIX);
        let named = locals.iter().filter(is_an_argument);
        let stamps: Vec<LaunchJoins> = named.map(|local| local.launch_joins).collect();
        assert!(!stamps.is_empty(), "what `{call}` is given has a name");
        for stamp in stamps {
            assert_eq!(stamp, LaunchJoins::AwaitedAtEveryNormalExit, "{call}");
        }
    }
}
