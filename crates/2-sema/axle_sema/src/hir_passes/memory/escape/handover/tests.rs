//! The handover stamp read back off real front-end output, and the release the
//! frame gives up because of it.

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArgHandover, CountSource, HandedRelease, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind,
};

use crate::tests;

/// Every launch's handover in `function`, in walk order.
fn handovers(program: &HirProgram, function: &str) -> Vec<Vec<ArgHandover>> {
    struct Launches(Vec<Vec<ArgHandover>>);
    impl HirVisit for Launches {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Spawn(spawn) = &expr.kind {
                let args = spawn.launch_args().len();
                self.0
                    .push((0..args).map(|i| spawn.arg_handover(i).clone()).collect());
            }
            walk_hir_expr(self, expr);
        }
    }
    let f = tests::user_fn(program, function);
    let mut launches = Launches(Vec::new());
    launches.visit_block(&f.body);
    launches.0
}

/// How many array releases `function`'s body carries.
fn array_releases(program: &HirProgram, function: &str) -> usize {
    struct Releases(usize);
    impl HirVisit for Releases {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if matches!(
                stmt.kind,
                HirStmtKind::FreeArray { .. } | HirStmtKind::DropArray { .. }
            ) {
                self.0 += 1;
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let f = tests::user_fn(program, function);
    let mut releases = Releases(0);
    releases.visit_block(&f.body);
    releases.0
}

const SUM: &str = "fn sum(a : i32[]) : i32 {
    let mut t : i32 = 0;
    for (i of 0..a.length) { t = t + a[i]; }
    return t;
}
";

/// A buffer the frame fills and then launches with, naming it no more, is
/// the task's: the worker releases it and the frame does not.
#[test]
fn test_handover_buffer_last_used_by_the_launch_is_transferred() {
    let src = format!(
        "{SUM}fn start(n : i32) : Future<i32> {{
    let mut a : i32[] = new i32[n];
    for (i of 0..n) {{ a[i] = 1; }}
    return spawn sum(a);
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert!(
        matches!(
            stamped.first().and_then(|h| h.first()),
            Some(ArgHandover::Transferred(HandedRelease::Array(_)))
        ),
        "the buffer must be handed to the task: {stamped:?}"
    );
    assert_eq!(
        array_releases(&hir, "start"),
        0,
        "the frame must not release a buffer it handed to a task"
    );
}

/// The error side: a buffer the frame reads after the launch stays the
/// frame's, released at its scope exit as before.
#[test]
fn test_handover_buffer_read_after_the_launch_stays_with_the_frame() {
    let src = format!(
        "{SUM}fn start(n : i32) : i32 {{
    let mut a : i32[] = new i32[n];
    a[0] = 1;
    let mut f : Future<i32> = spawn sum(a);
    let r : i32 = await f;
    return r + a[0];
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert_eq!(
        stamped.first().and_then(|h| h.first()),
        Some(&ArgHandover::Lent),
        "a buffer the frame still reads is not the task's: {stamped:?}"
    );
    assert!(
        array_releases(&hir, "start") > 0,
        "the frame keeps its release"
    );
}

/// A `Shared<T>` the frame keeps is co-owned: raised for the task.
#[test]
fn test_handover_shared_name_is_co_owned_and_raised() {
    let src = "class Cell { pub(file) v : i32; constructor(v : i32) { self.v = v; } }
fn read(c : Shared<Cell>) : i32 { return c.v; }
fn start() : Future<i32> {
    let mut c : Shared<Cell> = share new Cell(4);
    return spawn read(c);
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert!(
        matches!(
            stamped.first().and_then(|h| h.first()),
            Some(ArgHandover::CoOwned {
                count: CountSource::Raised,
                ..
            })
        ),
        "a named strong reference is raised for the task: {stamped:?}"
    );
}

/// A stdlib handle stays open for the task rather than closed under it.
#[test]
fn test_handover_stdlib_handle_is_abandoned_by_the_frame() {
    let src = "use std::concurrent::AtomicI32;
fn bump(a : AtomicI32) : i32 { return a.incrementAndGet(); }
fn start() : Future<i32> {
    let mut a : AtomicI32 = new AtomicI32(1);
    let mut f : Future<i32> = spawn bump(a);
    a.incrementAndGet();
    return f;
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert_eq!(
        stamped.first().and_then(|h| h.first()),
        Some(&ArgHandover::Abandoned),
        "{stamped:?}"
    );
}

/// `owns_ffi_string` of the local named `name` in `function`.
fn owns_string(program: &HirProgram, function: &str, name: &str) -> bool {
    program
        .functions
        .iter()
        .find(|f| f.name == function)
        .and_then(|f| f.locals.iter().find(|l| l.name == name))
        .unwrap_or_else(|| panic!("the fixture declares `{name}` in `{function}`"))
        .owns_ffi_string
}

/// A `string` the frame builds and last uses as a launch argument is the
/// task's, and the frame's scope-exit free is withheld: the task may run on
/// after the frame returns, reading the buffer.
#[test]
fn test_handover_string_last_used_by_the_launch_is_transferred() {
    let src = "fn measure(s : string) : i32 { return s.length; }
fn start(x : string) : Future<i32> {
    let mut s : string = x + \"!\";
    return spawn measure(s);
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert_eq!(
        stamped.first().and_then(|h| h.first()),
        Some(&ArgHandover::Transferred(HandedRelease::String)),
        "{stamped:?}"
    );
    assert!(
        !owns_string(&hir, "start", "s"),
        "the frame must not free a string a task reads"
    );
}

const HOLDER: &str = "class Node { pub(file) v : i32; constructor(v : i32) { self.v = v; } }
class Holder {
    pub(file) n : Node;
    constructor(own n : Node) { self.n = n; }
}
fn child(h : Holder) : Node { return h.n; }
fn readNode(n : Node) : i32 { return n.v; }
fn makeHolder() : Holder { return new Holder(new Node(3)); }
";

/// A target that may hand back a field of its argument keeps the argument
/// with the frame, last use or not: released by the worker, it would take the
/// field the task resolved to with it.
#[test]
fn test_handover_argument_of_an_alias_returning_target_stays_with_the_frame() {
    let src = format!(
        "{HOLDER}fn start() : i32 {{
    let h : Holder = makeHolder();
    let mut f : Future<Node> = spawn child(h);
    let mut n : Node = await f;
    return n.v;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert_eq!(
        stamped.first().and_then(|h| h.first()),
        Some(&ArgHandover::Lent),
        "{stamped:?}"
    );
}

/// An awaited value whose launch proves nothing is not this frame's to give
/// away: handing it to a second task would release an object its holder
/// still owns.
#[test]
fn test_handover_awaited_alias_is_not_handed_on() {
    let src = format!(
        "{HOLDER}fn start() : i32 {{
    let h : Holder = makeHolder();
    let mut f : Future<Node> = spawn child(h);
    let mut n : Node = await f;
    let g : Future<i32> = spawn readNode(n);
    let r : i32 = await g;
    return r + h.n.v;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert_eq!(
        stamped.get(1).and_then(|h| h.first()),
        Some(&ArgHandover::Lent),
        "{stamped:?}"
    );
}

/// An object made at the launch and named nowhere is the task's.
#[test]
fn test_handover_fresh_object_argument_is_transferred() {
    let src = "class Box { pub(file) v : i32; constructor(v : i32) { self.v = v; } }
fn read(b : Box) : i32 { return b.v; }
fn start() : Future<i32> {
    return spawn read(new Box(3));
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert!(
        matches!(
            stamped.first().and_then(|h| h.first()),
            Some(ArgHandover::Transferred(HandedRelease::Object(Some(_))))
        ),
        "{stamped:?}"
    );
}

/// The `result_release` of every launch in `function`, in walk order.
fn result_walks(program: &HirProgram, function: &str) -> Vec<Option<HandedRelease>> {
    struct Launches(Vec<Option<HandedRelease>>);
    impl HirVisit for Launches {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Spawn(spawn) = &expr.kind {
                self.0.push(spawn.result_release.clone());
            }
            walk_hir_expr(self, expr);
        }
    }
    let f = tests::user_fn(program, function);
    let mut launches = Launches(Vec::new());
    launches.visit_block(&f.body);
    launches.0
}

/// A thread's `T[]` result has no runtime release a kind could name: the escape
/// pass stamps the walk the worker runs, under the entry's sole-owner proof.
#[test]
fn test_handover_thread_array_result_is_walked_by_the_worker() {
    let src = "use std::concurrent::Thread;
use std::lang::IllegalStateException;
fn mk(v : i32) : i32[] { return [v, v + 1]; }
fn start() : i32 ! IllegalStateException {
    let mut t : Thread = Thread::run(mk, 1);
    t.join();
    return 0;
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    let walks = result_walks(&hir, "start");
    assert!(
        matches!(walks.first(), Some(Some(HandedRelease::Array(_)))),
        "the array result must be released by the worker: {walks:?}"
    );
}

/// A thread's stdlib handle result is an `i64` registry index, released by the
/// class's native `__release` — not an `AsyncDropKind` (which refuses a handle)
/// and not a `free` of the index. Stamped `Handle`, the class's teardown
/// resolved off `stdlib_handle_teardowns`, under the entry's sole-owner proof.
#[test]
fn test_handover_thread_handle_result_is_walked_by_the_worker() {
    let src = "use std::concurrent::AtomicI32;
use std::concurrent::Thread;
use std::lang::IllegalStateException;
fn openHandle() : AtomicI32 { return new AtomicI32(0); }
fn start() : i32 ! IllegalStateException {
    let mut t : Thread = Thread::run(openHandle);
    t.join();
    return 0;
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    let walks = result_walks(&hir, "start");
    assert!(
        matches!(walks.first(), Some(Some(HandedRelease::Handle(_)))),
        "the handle result must be released by the worker: {walks:?}"
    );
}

const OBJECT_ENTRIES: &str = "use std::concurrent::Thread;
use std::lang::IllegalStateException;
class Box { pub(file) v : i32; constructor(v : i32) { self.v = v; } }
fn forward(own b : Box) : Box { return b; }
fn fresh(v : i32) : Box { return new Box(v); }
";

/// An entry that hands back the object it was given through `own` leaves its
/// caller the sole owner, but not a fresh allocation: the worker is the last
/// holder, and the walk is the only release that reaches it.
#[test]
fn test_handover_thread_object_handed_back_from_an_own_parameter_is_walked() {
    let src = format!(
        "{OBJECT_ENTRIES}fn start() : i32 ! IllegalStateException {{
    let mut t : Thread = Thread::run(forward, new Box(3));
    t.join();
    return 0;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    let walks = result_walks(&hir, "start");
    assert!(
        matches!(walks.first(), Some(Some(HandedRelease::Object(Some(_))))),
        "the object result must be released by the worker: {walks:?}"
    );
}

/// A fresh object is released through the kind the analyses phase stamps, so no
/// second release is stamped here.
#[test]
fn test_handover_thread_control_fresh_object_result_is_left_to_its_kind() {
    let src = format!(
        "{OBJECT_ENTRIES}fn start() : i32 ! IllegalStateException {{
    let mut t : Thread = Thread::run(fresh, 3);
    t.join();
    return 0;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    assert_eq!(result_walks(&hir, "start"), vec![None]);
}

/// A borrowed object handed back is refused by E0513 before the worker could
/// release it, so no entry of that shape reaches the walk. The array entry
/// below is the borrowed-alias shape that still compiles.
#[test]
fn test_handover_thread_object_returned_from_a_borrow_is_refused() {
    let src = format!(
        "{OBJECT_ENTRIES}fn same(b : Box) : Box {{ return b; }}
fn start() : i32 ! IllegalStateException {{
    let b : Box = new Box(3);
    let mut t : Thread = Thread::run(same, b);
    t.join();
    return b.v;
}}
"
    );
    let errors = tests::analyze_code(&src).expect_err("a returned borrow is refused");
    assert!(
        errors
            .iter()
            .any(|e| e.code == crate::error::ErrorCode::E0513),
        "{errors:?}"
    );
}

/// The error side: an entry that may hand back storage its caller holds is not
/// proven to transfer, so its result is left alone.
#[test]
fn test_handover_thread_result_of_an_alias_returning_entry_is_not_walked() {
    let src = "use std::concurrent::Thread;
use std::lang::IllegalStateException;
fn same(a : i32[]) : i32[] { return a; }
fn start() : i32 ! IllegalStateException {
    let mut a : i32[] = [1, 2];
    let mut t : Thread = Thread::run(same, a);
    t.join();
    return a[0];
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    let walks = result_walks(&hir, "start");
    assert_eq!(walks, vec![None], "{walks:?}");
}

/// A task hands its value to the `await`: no walk belongs to it.
#[test]
fn test_handover_task_result_is_never_walked() {
    let src = "fn mk(v : i32) : i32[] { return [v, v + 1]; }
fn start() : Future<i32[]> {
    return spawn mk(1);
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    assert_eq!(result_walks(&hir, "start"), vec![None]);
}

/// A launch argument that is a call handing its caller a fresh object is that
/// object's only holder, so the task is handed its release.
#[test]
fn test_handover_call_result_argument_is_transferred() {
    let src = "class Box { pub(file) v : i32; constructor(v : i32) { self.v = v; } }
fn read(b : Box) : i32 { return b.v; }
fn make(v : i32) : Box { return new Box(v); }
fn start() : Future<i32> {
    return spawn read(make(3));
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert!(
        matches!(
            stamped.first().and_then(|h| h.first()),
            Some(ArgHandover::Transferred(HandedRelease::Object(Some(_))))
        ),
        "{stamped:?}"
    );
}

/// The same buffer launched twice: each task reads it while the frame still
/// names it, so neither launch is the frame's last use and neither hands it over.
#[test]
fn test_handover_buffer_launched_twice_is_lent_to_both_tasks() {
    let src = format!(
        "{SUM}fn start(n : i32) : i32 {{
    let mut a : i32[] = new i32[n];
    for (i of 0..n) {{ a[i] = 1; }}
    let mut f : Future<i32> = spawn sum(a);
    let mut g : Future<i32> = spawn sum(a);
    let r : i32 = await f;
    let s : i32 = await g;
    return r + s;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert_eq!(stamped.len(), 2, "{stamped:?}");
    assert!(
        stamped
            .iter()
            .all(|h| h.first() == Some(&ArgHandover::Lent)),
        "{stamped:?}"
    );
}

/// A shared value created at the launch is one fresh reference, and the task is
/// handed that one count.
#[test]
fn test_handover_fresh_shared_argument_hands_its_one_count_over() {
    let src = "class Cell { pub(file) v : i32; constructor(v : i32) { self.v = v; } }
fn read(c : Shared<Cell>) : i32 { return c.v; }
fn start() : Future<i32> {
    return spawn read(share new Cell(4));
}
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    let stamped = handovers(&hir, "start");
    assert!(
        matches!(
            stamped.first().and_then(|h| h.first()),
            Some(ArgHandover::CoOwned {
                count: CountSource::Handed,
                ..
            })
        ),
        "a fresh reference is handed, not raised: {stamped:?}"
    );
}

/// Every statement of `function` that releases an owned object, a `dyn Trait`
/// value or a raw allocation.
fn object_releases(program: &HirProgram, function: &str) -> usize {
    struct Releases(usize);
    impl HirVisit for Releases {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if matches!(
                stmt.kind,
                HirStmtKind::Free(_)
                    | HirStmtKind::DropOwnedObject { .. }
                    | HirStmtKind::DropTraitObject { .. }
            ) {
                self.0 += 1;
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let f = tests::user_fn(program, function);
    let mut releases = Releases(0);
    releases.visit_block(&f.body);
    releases.0
}

const CELL: &str = "class Cell { pub(file) v : i32; constructor(v : i32) { self.v = v; } }
fn read(c : Cell) : i32 { return c.v; }
fn take(own c : Cell) : i32 { return c.v; }
";

/// The one stamp of the one launch of `start`.
fn only_handover(program: &HirProgram) -> ArgHandover {
    let stamped = handovers(program, "start");
    assert_eq!(stamped.len(), 1, "one launch expected: {stamped:?}");
    assert_eq!(stamped[0].len(), 1, "one argument expected: {stamped:?}");
    stamped[0][0].clone()
}

/// An `own` parameter whose only appearance is the launch is the task's: the
/// worker releases it, and the frame — which withholds an `own` parameter handed
/// to any launch — releases nothing.
#[test]
fn test_handover_own_param_launched_once_is_transferred() {
    let src = format!("{CELL}fn start(own c : Cell) : Future<i32> {{ return spawn read(c); }}\n");
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    assert!(
        matches!(
            only_handover(&hir),
            ArgHandover::Transferred(HandedRelease::Object(_))
        ),
        "{:?}",
        handovers(&hir, "start")
    );
    assert_eq!(object_releases(&hir, "start"), 0);
}

/// The same hand-over to a platform thread.
#[test]
fn test_handover_own_param_given_to_a_thread_is_transferred() {
    let src = format!(
        "use std::concurrent::Thread;
use std::lang::IllegalStateException;
{CELL}fn start(own c : Cell) : Thread ! IllegalStateException {{ return Thread::run(read, c); }}\n"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    assert!(matches!(
        only_handover(&hir),
        ArgHandover::Transferred(HandedRelease::Object(_))
    ));
}

/// The launch need not be at the function's top: a branch runs at most once.
#[test]
fn test_handover_own_param_launched_in_a_branch_is_transferred() {
    let src = format!(
        "{CELL}fn pick(own c : Cell, flag : bool) : i32 {{
    if (flag) {{
        let f : Future<i32> = spawn read(c);
        return await f;
    }}
    return 0;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    let stamped = handovers(&hir, "pick");
    assert!(
        matches!(
            stamped.first().and_then(|h| h.first()),
            Some(ArgHandover::Transferred(HandedRelease::Object(_)))
        ),
        "{stamped:?}"
    );
}

/// A parameter the body reads again is not given away: the frame would be
/// reading what the worker may already have released.
#[test]
fn test_handover_own_param_read_after_the_launch_stays_lent() {
    let src = format!(
        "{CELL}fn start(own c : Cell) : i32 {{
    let f : Future<i32> = spawn read(c);
    let r : i32 = await f;
    return r + c.v;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    assert_eq!(only_handover(&hir), ArgHandover::Lent);
}

/// A read before the launch counts too: the question is asked of the whole
/// body, not of the statements after the launch.
#[test]
fn test_handover_own_param_read_before_the_launch_stays_lent() {
    let src = format!(
        "{CELL}fn start(own c : Cell) : i32 {{
    let v : i32 = c.v;
    let f : Future<i32> = spawn read(c);
    return await f;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    assert_eq!(only_handover(&hir), ArgHandover::Lent);
}

/// A launch in a loop runs again, and a worker releasing the parameter once per
/// turn would release it more than once.
#[test]
fn test_handover_own_param_launched_in_a_loop_stays_lent() {
    let src = format!(
        "{CELL}fn start(own c : Cell) : i32 {{
    let mut total : i32 = 0;
    for (i of 0..3) {{
        let f : Future<i32> = spawn read(c);
        total = total + await f;
    }}
    return total;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    assert_eq!(only_handover(&hir), ArgHandover::Lent);
}

/// A target that takes the parameter `own` releases it itself: the worker must
/// not, or the object is released twice.
#[test]
fn test_handover_own_param_to_an_own_target_stays_lent() {
    let src = format!("{CELL}fn start(own c : Cell) : Future<i32> {{ return spawn take(c); }}\n");
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    assert_eq!(only_handover(&hir), ArgHandover::Lent);
}

/// A `dyn Trait` parameter is released by the tag dispatch the frame's scope
/// exit would run.
#[test]
fn test_handover_own_trait_param_is_transferred_as_a_trait_release() {
    let src = "trait Job { fn run(self) : i32; }
class Impl : Job { pub fn run(self) : i32 { return 3; } }
fn execute(j : Job) : i32 { return j.run(); }
fn start(own j : Job) : Future<i32> { return spawn execute(j); }
";
    let hir = tests::analyze_code(src).expect("the fixture compiles");
    assert!(
        matches!(
            only_handover(&hir),
            ArgHandover::Transferred(HandedRelease::Trait(_))
        ),
        "{:?}",
        handovers(&hir, "start")
    );
    assert_eq!(object_releases(&hir, "start"), 0);
}

const JOB: &str = "class Inner { pub(file) x : i32; constructor(x : i32) { self.x = x; } }
class Job { pub(file) inner : Inner; constructor(own i : Inner) { self.inner = i; } }
fn work(i : Inner) : i32 { return i.x; }
";

/// An argument that reads a field of an object the frame never names again
/// hands the whole object over: the worker releases it, and the frame — which
/// files no release for an escaping allocation — releases nothing.
#[test]
fn test_handover_field_of_an_object_named_once_hands_the_object_over() {
    let src = format!(
        "{JOB}fn start() : Future<i32> {{
    let j : Job = new Job(new Inner(3));
    return spawn work(j.inner);
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    assert!(
        matches!(
            only_handover(&hir),
            ArgHandover::RootTransferred {
                release: HandedRelease::Object(_),
                ..
            }
        ),
        "{:?}",
        handovers(&hir, "start")
    );
    assert_eq!(object_releases(&hir, "start"), 0);
}

/// The error side: an object the frame reads again after the launch is not the
/// task's, since the worker may already have released it.
#[test]
fn test_handover_field_of_an_object_read_after_the_launch_stays_lent() {
    let src = format!(
        "{JOB}fn start() : i32 {{
    let j : Job = new Job(new Inner(3));
    let f : Future<i32> = spawn work(j.inner);
    let r : i32 = await f;
    return r + j.inner.x;
}}
"
    );
    let hir = tests::analyze_code(&src).expect("the fixture compiles");
    assert_eq!(only_handover(&hir), ArgHandover::Lent);
}
