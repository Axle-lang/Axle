//! Per-path guards for the release pass, read from source programs.
//!
//! Each program is lowered through the front end and the release statements
//! sema inserts are read back as the local each one names, in emission order.
//! A total can be right while one path releases twice and another never
//! releases, so the assertions follow one path at a time: the statements of an
//! `if` arm, the statements after it, or the whole body when the body is one
//! path.
//!
//! The owners are heap arrays built from a parameter length. A class that does
//! not escape is promoted to the stack and releases nothing, so an array is the
//! shape whose release is always a statement.
//!
//! A buffer the frame alone reaches (only indexed, measured or lent) lives in
//! the frame's arena and owes no release: outside a loop the function's rewind
//! reclaims it, and in the body of a loop whose iteration keeps its arena
//! storage the per-iteration rewind does. Each owner whose release is under test
//! therefore also appears as a whole value, `let pinned_x : i64[] = x;`, which
//! keeps it on the heap with its release and leaves the release order and the
//! calls of the body untouched.

use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::test_support::flagged_names;
use crate::tests::analyze_code_uninlined;
use crate::tests::user_fn;

/// The local each release statement under a walk names, in the order it is met.
#[derive(Default)]
struct Releases {
    locals: Vec<LocalId>,
}

impl HirVisit for Releases {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let ptr = match &stmt.kind {
            HirStmtKind::FreeArray { ptr, .. }
            | HirStmtKind::DropArray { ptr, .. }
            | HirStmtKind::StackDtor { ptr, .. }
            | HirStmtKind::DropOwnedObject { ptr, .. }
            | HirStmtKind::DropTraitObject { ptr, .. } => Some(ptr),
            _ => None,
        };
        if let Some(HirExprKind::Local(local)) = ptr.map(|p| &p.kind) {
            self.locals.push(*local);
        }
        walk_hir_stmt(self, stmt);
    }
}

fn releases_in(block: &HirBlock) -> Vec<LocalId> {
    let mut releases = Releases::default();
    releases.visit_block(block);
    releases.locals
}

fn releases_in_stmts(stmts: &[HirStmt]) -> Vec<LocalId> {
    let mut releases = Releases::default();
    for stmt in stmts {
        releases.visit_stmt(stmt);
    }
    releases.locals
}

/// The releases each call's unwind edge replays, one list per call in source order.
#[derive(Default)]
struct StampedCalls {
    per_call: Vec<Vec<LocalId>>,
}

impl HirVisit for StampedCalls {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            self.per_call
                .push(releases_in_stmts(call.effect.unwind_cleanups()));
        }
        walk_hir_expr(self, expr);
    }
}

fn local_named(f: &HirFunction, name: &str) -> LocalId {
    f.locals
        .iter()
        .find(|l| l.name == name)
        .map(|l| l.id)
        .unwrap_or_else(|| panic!("`{name}` is a local of `{}`", f.name))
}

/// The first `if` written directly in the body of `f`.
fn first_if(f: &HirFunction) -> &HirIfStmt {
    f.body
        .stmts
        .iter()
        .find_map(|stmt| match &stmt.kind {
            HirStmtKind::If(ifs) => Some(ifs),
            _ => None,
        })
        .unwrap_or_else(|| panic!("`{}` branches once", f.name))
}

fn is_assign_to_a_local(stmt: &HirStmt) -> bool {
    matches!(&stmt.kind, HirStmtKind::Expression(e)
        if matches!(&e.kind, HirExprKind::Assign(HirAssignExpr { target: HirLValue::Local(_), .. })))
}

/// The value a `return` yields is a temp declared before the owner is released.
///
/// The return reads through the owner, so the value is computed into a temp
/// ahead of the release; the temp is then what the `return` yields.
fn assert_return_value_is_computed_before_the_release(f: &HirFunction) {
    let body = &f.body.stmts;
    let ret = body.last().expect("the body ends in its return");
    let HirStmtKind::Return(Some(value)) = &ret.kind else {
        panic!("the body ends in a value-returning return");
    };
    let HirExprKind::Local(tmp) = value.kind else {
        panic!("the return yields a temp, not the read itself");
    };
    let declared_at = body
        .iter()
        .position(|s| matches!(&s.kind, HirStmtKind::VariableDecl(d) if d.local == tmp))
        .expect("the temp is declared before the return");
    let released_at = body
        .iter()
        .position(|s| !releases_in_stmts(std::slice::from_ref(s)).is_empty())
        .expect("the owner is released");
    assert!(
        declared_at < released_at,
        "the value must be read before its owner is freed: {:?}",
        body.iter().map(|s| &s.kind).collect::<Vec<_>>()
    );
}

/// The shape a tail-returning function with two arrays and an early return takes.
const TWO_ARRAYS_EARLY_RETURN: &str = "
fn early(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    var b : i64[] = new i64[n];
    a[0] = 1;
    b[0] = 2;
    let pinned_a : i64[] = a;
    let pinned_b : i64[] = b;
    if (c) { return 0; }
    return 1;
}
";

/// Two arrays, one returned on each path: each path releases the one it keeps.
#[test]
fn test_return_of_one_owner_skips_it_and_releases_the_other_on_that_path() {
    let program = analyze_code_uninlined(
        "
fn pick(n : i64, c : bool) : i64[] {
    var a : i64[] = new i64[n];
    var b : i64[] = new i64[n];
    if (c) { return a; }
    return b;
}
",
    );
    let f = user_fn(&program, "pick");
    let (a, b) = (local_named(f, "a"), local_named(f, "b"));
    assert_eq!(
        releases_in(&first_if(f).then_block),
        vec![b],
        "the arm returns `a`, so only `b` is released on it"
    );
    assert_eq!(
        releases_in(&f.body),
        vec![b, a],
        "the fall-through returns `b`, so `a` is released after the `if`"
    );
}

/// Two live arrays and an early return: the return releases both in reverse
/// declaration order, and the fall-through releases both again on its own path.
#[test]
fn test_early_return_releases_every_live_array_in_reverse_declaration_order() {
    let program = analyze_code_uninlined(TWO_ARRAYS_EARLY_RETURN);
    let f = user_fn(&program, "early");
    let (a, b) = (local_named(f, "a"), local_named(f, "b"));
    assert_eq!(
        releases_in(&f.body),
        vec![b, a, b, a],
        "the early return and the fall-through each release `b` then `a`"
    );
}

/// `break` releases the loop body's owner, and the owner declared before the
/// loop stays until the function exits.
#[test]
fn test_break_releases_the_loop_body_owner_and_not_the_one_outside_it() {
    let program = analyze_code_uninlined(
        "
fn scan(n : i64, c : bool) : i64 {
    var outer : i64[] = new i64[n];
    outer[0] = 2;
    let pinned_outer : i64[] = outer;
    var i : i64 = 0;
    while (i < n) {
        var inner : i64[] = new i64[n];
        inner[0] = 1;
        let pinned_inner : i64[] = inner;
        if (c) { break; }
        i = i + 1;
    }
    return 0;
}
",
    );
    let f = user_fn(&program, "scan");
    let (inner, outer) = (local_named(f, "inner"), local_named(f, "outer"));
    assert_eq!(
        releases_in(&f.body),
        vec![inner, inner, outer],
        "the break releases `inner`, the body end releases it again on the \
         other path, and `outer` is released once at the return"
    );
}

/// `continue` releases the loop body's owner before the next iteration, and
/// leaves the owner declared before the loop alone.
#[test]
fn test_continue_releases_the_loop_body_owner_and_not_the_one_outside_it() {
    let program = analyze_code_uninlined(
        "
fn skip(n : i64, c : bool) : i64 {
    var outer : i64[] = new i64[n];
    outer[0] = 2;
    let pinned_outer : i64[] = outer;
    var i : i64 = 0;
    while (i < n) {
        var inner : i64[] = new i64[n];
        inner[0] = 1;
        let pinned_inner : i64[] = inner;
        if (c) { continue; }
        i = i + 1;
    }
    return 0;
}
",
    );
    let f = user_fn(&program, "skip");
    let (inner, outer) = (local_named(f, "inner"), local_named(f, "outer"));
    assert_eq!(
        releases_in(&f.body),
        vec![inner, inner, outer],
        "`continue` releases the body's owner; `outer` is released once, at the return"
    );
}

/// A `return` from a nested block releases the inner owner first, then the
/// outer one, and the fall-through releases the outer one on its own path.
#[test]
fn test_return_from_a_nested_block_releases_the_inner_owner_then_the_outer() {
    let program = analyze_code_uninlined(
        "
fn nested(n : i64, c : bool) : i64 {
    var outer : i64[] = new i64[n];
    outer[0] = 1;
    let pinned_outer : i64[] = outer;
    if (c) {
        var inner : i64[] = new i64[n];
        inner[0] = 2;
        let pinned_inner : i64[] = inner;
        return 1;
    }
    return 2;
}
",
    );
    let f = user_fn(&program, "nested");
    let (inner, outer) = (local_named(f, "inner"), local_named(f, "outer"));
    assert_eq!(
        releases_in(&f.body),
        vec![inner, outer, outer],
        "the arm releases its own block before the function's frame"
    );
}

/// An explicit `drop` releases the array once; the `return` after it does not
/// release it again.
#[test]
fn test_explicit_drop_then_return_releases_the_array_once() {
    let program = analyze_code_uninlined(
        "
fn dropped(n : i64) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 1;
    drop a;
    return 0;
}
",
    );
    let f = user_fn(&program, "dropped");
    let a = local_named(f, "a");
    assert_eq!(
        releases_in(&f.body),
        vec![a],
        "a hand `drop` retracts the scope release it stands for"
    );
}

/// Passing an array to an `own` parameter moves it: the caller releases
/// nothing, and the callee releases the storage it took over.
#[test]
fn test_array_moved_into_an_own_parameter_is_not_released_by_the_caller() {
    let program = analyze_code_uninlined(
        "
fn consume(own xs : i64[]) : i64 {
    let n : i64 = xs.length;
    return n;
}

fn caller(n : i64) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 3;
    return consume(own a);
}
",
    );
    let caller = user_fn(&program, "caller");
    let consume = user_fn(&program, "consume");
    assert!(
        releases_in(&caller.body).is_empty(),
        "the storage left with the call, so the caller owes no release"
    );
    assert_eq!(
        releases_in(&consume.body).len(),
        1,
        "the callee releases the array it took over, exactly once"
    );
}

/// An `own` parameter is released on every path that does not hand it on.
#[test]
fn test_own_array_parameter_is_released_on_each_path_through_an_early_return() {
    let program = analyze_code_uninlined(
        "
fn guard(own xs : i64[], c : bool) : i64 {
    if (c) { return 0; }
    let n : i64 = xs.length;
    return n;
}
",
    );
    let releases = releases_in(&user_fn(&program, "guard").body);
    assert_eq!(releases.len(), 2, "one release per path: {releases:?}");
    assert_eq!(
        releases[0], releases[1],
        "both paths release the one parameter binding"
    );
}

/// The callee the next three cases hand their `own` parameter to.
const OWN_EATER: &str = "fn eat(own xs : i64[]) : void {}
";

/// An `own` parameter handed on by a statement of the body's own block, after
/// an early `return`, is owed on the path that returned: the hand-off is
/// conditional although no block separates it from the binding. Without the
/// early exit counting as a reason, the scan sees one unconditional move, the
/// parameter keeps its body-wide withholding, and the `return` releases nothing.
#[test]
fn test_own_parameter_handed_on_after_an_early_return_is_flagged() {
    let program = analyze_code_uninlined(&format!(
        "{OWN_EATER}fn guard(own xs : i64[], n : i64) : void {{
    if (n == 0) {{ return; }}
    eat(own xs);
}}
"
    ));
    let guard = user_fn(&program, "guard");
    assert_eq!(flagged_names(guard), vec!["__owned_xs".to_string()]);
    assert!(
        !releases_in(&guard.body).is_empty(),
        "the path that returned releases the parameter"
    );
}

/// The same shape through a call to the function itself.
#[test]
fn test_own_parameter_handed_to_a_self_call_after_an_early_return_is_flagged() {
    let program = analyze_code_uninlined(
        "fn descend(own xs : i64[], n : i64) : void {
    if (n == 0) { return; }
    descend(own xs, n - 1);
}
",
    );
    let descend = user_fn(&program, "descend");
    assert_eq!(flagged_names(descend), vec!["__owned_xs".to_string()]);
}

/// An exit written **after** the hand-off skips nothing: the move runs on every
/// path, which the withholding already answers.
#[test]
fn test_own_parameter_handed_on_before_an_exit_is_not_flagged() {
    let program = analyze_code_uninlined(&format!(
        "{OWN_EATER}fn guard(own xs : i64[], n : i64) : void {{
    eat(own xs);
    if (n == 0) {{ return; }}
}}
"
    ));
    assert!(flagged_names(user_fn(&program, "guard")).is_empty());
}

/// A borrowed parameter belongs to the caller, so its callee releases nothing.
#[test]
fn test_borrowed_array_parameter_is_not_released_by_its_callee() {
    let program = analyze_code_uninlined(
        "
fn peek(xs : i64[]) : i64 {
    let n : i64 = xs.length;
    return n;
}
",
    );
    assert!(
        releases_in(&user_fn(&program, "peek").body).is_empty(),
        "a borrowed parameter is the caller's storage"
    );
}

/// A computed store copies the buffer it displaces into a temp ahead of the
/// store and frees the copy behind it, so a count that raises leaves the name
/// holding the buffer for scope exit to release once. The name itself is freed
/// once more at the return, for the buffer it ends up holding.
#[test]
fn test_reassigned_array_releases_the_displaced_buffer_after_the_store() {
    let program = analyze_code_uninlined(
        "
fn swap(n : i64) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 1;
    a = new i64[n + 1];
    a[0] = 2;
    return 0;
}
",
    );
    let f = user_fn(&program, "swap");
    let a = local_named(f, "a");
    let displaced_copy = releases_in(&f.body)[0];
    assert_ne!(
        displaced_copy, a,
        "the displaced buffer is freed through a copy"
    );
    assert_eq!(
        releases_in(&f.body),
        vec![displaced_copy, a],
        "one release for the displaced buffer, one for the one held at the return"
    );
    let released_at = f
        .body
        .stmts
        .iter()
        .position(|s| !releases_in_stmts(std::slice::from_ref(s)).is_empty())
        .expect("the displaced buffer is released");
    let assigned_at = f
        .body
        .stmts
        .iter()
        .position(is_assign_to_a_local)
        .expect("the reassignment is a statement");
    assert!(
        assigned_at < released_at,
        "the displaced buffer is freed after the store that overwrites it"
    );
}

/// A declaration alias shares its owner's storage: each path releases it once.
#[test]
fn test_declaration_alias_is_released_once_on_each_exit_path() {
    let program = analyze_code_uninlined(
        "
fn alias(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    var b : i64[] = a;
    b[0] = 1;
    if (c) { return 0; }
    return 1;
}
",
    );
    let f = user_fn(&program, "alias");
    assert_eq!(
        releases_in(&first_if(f).then_block).len(),
        1,
        "the early return releases the one buffer both names reach"
    );
    assert_eq!(
        releases_in(&f.body).len(),
        2,
        "the early return and the fall-through each release it once"
    );
}

/// A local bound to a borrowed parameter is an alias the caller owns.
#[test]
fn test_alias_of_a_borrowed_parameter_releases_nothing() {
    let program = analyze_code_uninlined(
        "
fn view(xs : i64[]) : i64 {
    let b : i64[] = xs;
    let n : i64 = b.length;
    return n;
}
",
    );
    assert!(
        releases_in(&user_fn(&program, "view").body).is_empty(),
        "an alias of a borrowed parameter inherits the caller's ownership"
    );
}

/// An array declared inside an `if` arm is released at the end of that arm,
/// and the outer array after it.
#[test]
fn test_block_scoped_array_is_released_at_its_block_end() {
    let program = analyze_code_uninlined(
        "
fn scoped(n : i64, c : bool) : i64 {
    var outer : i64[] = new i64[n];
    outer[0] = 2;
    let pinned_outer : i64[] = outer;
    if (c) {
        var t : i64[] = new i64[n];
        t[0] = 1;
        let pinned_t : i64[] = t;
    }
    return 0;
}
",
    );
    let f = user_fn(&program, "scoped");
    let (t, outer) = (local_named(f, "t"), local_named(f, "outer"));
    assert_eq!(
        releases_in(&first_if(f).then_block),
        vec![t],
        "the arm's array is released when the arm ends"
    );
    assert_eq!(releases_in(&f.body), vec![t, outer]);
}

/// The unpinned twin of the program above: every buffer is only indexed, so
/// each lives in the frame's arena and owes no release on any path.
#[test]
fn test_confined_arrays_outside_a_loop_are_not_released() {
    let program = analyze_code_uninlined(
        "
fn scoped(n : i64, c : bool) : i64 {
    var outer : i64[] = new i64[n];
    outer[0] = 2;
    if (c) {
        var t : i64[] = new i64[n];
        t[0] = 1;
    }
    return 0;
}
",
    );
    assert!(
        releases_in(&user_fn(&program, "scoped").body).is_empty(),
        "a buffer the frame alone reaches is reclaimed with the frame"
    );
}

/// The unpinned loop twin: a buffer declared in a loop body whose iteration
/// keeps its arena storage is bumped there, and the per-iteration rewind
/// reclaims it on the body's end and on the `break` alike.
#[test]
fn test_confined_array_in_a_rewinding_loop_is_released_on_no_path() {
    let program = analyze_code_uninlined(
        "
fn scan(n : i64, c : bool) : i64 {
    var i : i64 = 0;
    while (i < n) {
        var inner : i64[] = new i64[n];
        inner[0] = 1;
        if (c) { break; }
        i = i + 1;
    }
    return 0;
}
",
    );
    assert!(
        releases_in(&user_fn(&program, "scan").body).is_empty(),
        "the iteration's rewind reclaims the buffer, so no path frees it"
    );
}

/// A `return` inside a loop releases the body's owner, then the owner declared
/// before the loop; the fall-through releases both again on its own path.
#[test]
fn test_early_return_inside_a_loop_releases_the_body_owner_then_the_outer() {
    let program = analyze_code_uninlined(
        "
fn find(n : i64) : i64 {
    var outer : i64[] = new i64[n];
    outer[0] = 3;
    let pinned_outer : i64[] = outer;
    var i : i64 = 0;
    while (i < n) {
        var t : i64[] = new i64[n];
        t[0] = i;
        let pinned_t : i64[] = t;
        if (i == 2) { return 1; }
        i = i + 1;
    }
    return 0;
}
",
    );
    let f = user_fn(&program, "find");
    let (t, outer) = (local_named(f, "t"), local_named(f, "outer"));
    assert_eq!(
        releases_in(&f.body),
        vec![t, outer, t, outer],
        "the return path releases the body then the outer; the body end releases `t`; \
         the fall-through releases `outer`"
    );
}

/// An `else` arm that returns releases on its own path; the arm that falls
/// through releases nothing of its own.
#[test]
fn test_early_return_in_an_else_arm_releases_on_that_arm_only() {
    let program = analyze_code_uninlined(
        "
fn either(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 1;
    let pinned_a : i64[] = a;
    if (c) { a[0] = 2; } else { return 0; }
    return 1;
}
",
    );
    let f = user_fn(&program, "either");
    let a = local_named(f, "a");
    assert!(
        releases_in(&first_if(f).then_block).is_empty(),
        "the arm that falls through releases nothing before the tail"
    );
    assert_eq!(
        releases_in(&f.body),
        vec![a, a],
        "the `else` return releases `a`, and the tail releases it again"
    );
}

/// An owner declared before a loop is released once per exit, not once per
/// iteration.
#[test]
fn test_owner_outside_a_loop_is_released_once_per_exit_not_per_iteration() {
    let program = analyze_code_uninlined(
        "
fn loopExit(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 1;
    let pinned_a : i64[] = a;
    var i : i64 = 0;
    while (i < n) {
        if (c) { return 1; }
        i = i + 1;
    }
    return 0;
}
",
    );
    let f = user_fn(&program, "loopExit");
    let a = local_named(f, "a");
    assert_eq!(
        releases_in(&f.body),
        vec![a, a],
        "the return inside the loop and the fall-through each release `a` once"
    );
}

/// A `break` in the inner of two nested loops releases only the inner body's
/// owner, not the outer body's or the function's.
#[test]
fn test_nested_loops_break_releases_only_the_inner_body_owner() {
    let program = analyze_code_uninlined(
        "
fn nest(n : i64, c : bool) : i64 {
    var outer : i64[] = new i64[n];
    outer[0] = 1;
    let pinned_outer : i64[] = outer;
    var i : i64 = 0;
    while (i < n) {
        var mid : i64[] = new i64[n];
        mid[0] = 2;
        let pinned_mid : i64[] = mid;
        var j : i64 = 0;
        while (j < n) {
            var inner : i64[] = new i64[n];
            inner[0] = 3;
            let pinned_inner : i64[] = inner;
            if (c) { break; }
            j = j + 1;
        }
        i = i + 1;
    }
    return 0;
}
",
    );
    let f = user_fn(&program, "nest");
    let (inner, mid, outer) = (
        local_named(f, "inner"),
        local_named(f, "mid"),
        local_named(f, "outer"),
    );
    assert_eq!(
        releases_in(&f.body),
        vec![inner, inner, mid, outer],
        "the break releases the inner body only; the outer body releases `mid` at its end"
    );
}

/// A `return` three blocks deep releases the innermost owner first and the
/// function's owner last.
#[test]
fn test_early_return_from_a_deep_block_releases_innermost_first_across_three_frames() {
    let program = analyze_code_uninlined(
        "
fn deep(n : i64, c : bool) : i64 {
    var outer : i64[] = new i64[n];
    outer[0] = 1;
    let pinned_outer : i64[] = outer;
    var i : i64 = 0;
    while (i < n) {
        var t : i64[] = new i64[n];
        t[0] = 2;
        let pinned_t : i64[] = t;
        if (c) {
            var u : i64[] = new i64[n];
            u[0] = 3;
            let pinned_u : i64[] = u;
            return 1;
        }
        i = i + 1;
    }
    return 0;
}
",
    );
    let f = user_fn(&program, "deep");
    let (u, t, outer) = (
        local_named(f, "u"),
        local_named(f, "t"),
        local_named(f, "outer"),
    );
    assert_eq!(
        releases_in(&f.body),
        vec![u, t, outer, t, outer],
        "the return releases innermost first; the body end releases `t`; the fall-through releases `outer`"
    );
}

/// A scalar read through an owner is computed into a temp before the owner is
/// freed, so the `return` never reads storage already released.
#[test]
fn test_scalar_return_read_through_an_owner_is_computed_before_it_is_freed() {
    let program = analyze_code_uninlined(
        "
fn read(n : i64) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 4;
    let pinned_a : i64[] = a;
    let r : i64 = a[0];
    return r + 1;
}
",
    );
    assert_return_value_is_computed_before_the_release(user_fn(&program, "read"));
}

/// An element read returned directly is hoisted the same way: the element is
/// read before the array it lives in is freed.
#[test]
fn test_element_read_returned_through_an_owner_is_computed_before_it_is_freed() {
    let program = analyze_code_uninlined(
        "
fn first(n : i64) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 4;
    let pinned_a : i64[] = a;
    return a[0];
}
",
    );
    assert_return_value_is_computed_before_the_release(user_fn(&program, "first"));
}

/// A call's unwind edge replays only the owners live at that call: none before
/// the owner is declared, the owner after it.
#[test]
fn test_throwing_calls_replay_only_the_owners_live_at_each_call() {
    let program = analyze_code_uninlined(
        "
fn make(n : i64) : i64 { return n; }

fn stamp(n : i64) : i64 {
    let x : i64 = make(n);
    var a : i64[] = new i64[n];
    a[0] = x;
    let pinned_a : i64[] = a;
    let y : i64 = make(n);
    return y + a[0];
}
",
    );
    let f = user_fn(&program, "stamp");
    let a = local_named(f, "a");
    let mut calls = StampedCalls::default();
    calls.visit_block(&f.body);
    assert_eq!(
        calls.per_call,
        vec![Vec::new(), vec![a]],
        "the first call precedes the owner; the second replays it"
    );
}

/// A call after an inner block has closed replays only the owner that is
/// still open, not the one the block declared.
#[test]
fn test_call_after_an_inner_block_closes_replays_only_the_outer_owner() {
    let program = analyze_code_uninlined(
        "
fn make(n : i64) : i64 { return n; }

fn after(n : i64, c : bool) : i64 {
    var outer : i64[] = new i64[n];
    outer[0] = 1;
    let pinned_outer : i64[] = outer;
    if (c) {
        var t : i64[] = new i64[n];
        t[0] = 2;
        let pinned_t : i64[] = t;
    }
    let y : i64 = make(n);
    return y + outer[0];
}
",
    );
    let f = user_fn(&program, "after");
    let outer = local_named(f, "outer");
    let mut calls = StampedCalls::default();
    calls.visit_block(&f.body);
    assert_eq!(
        calls.per_call,
        vec![vec![outer]],
        "the closed block's owner is not replayed on a later call"
    );
}

/// An `own` parameter the body hands on along one arm only is released by the
/// callee on that arm and by this frame on the other: the forwarding arm frees
/// it only behind the flag its departure set, so nothing is freed twice.
#[test]
fn test_handed_on_own_parameter_is_released_only_behind_its_flag() {
    let program = analyze_code_uninlined(
        "
fn consume(own xs : i64[]) : i64 {
    let n : i64 = xs.length;
    return n;
}

fn pick(own xs : i64[], c : bool) : i64 {
    if (c) { return consume(own xs); }
    let n : i64 = xs.length;
    return n;
}
",
    );
    let f = user_fn(&program, "pick");
    let mut unguarded = Releases::default();
    first_if(f)
        .then_block
        .stmts
        .iter()
        .filter(|stmt| !matches!(stmt.kind, HirStmtKind::If(_)))
        .for_each(|stmt| unguarded.visit_stmt(stmt));
    assert!(
        unguarded.locals.is_empty(),
        "the forwarding arm frees nothing outside the guard of the flag it set"
    );
    assert_eq!(
        flagged_names(f),
        vec![naming::owned_param_binding_name("xs")],
        "the parameter's binding carries the flag that tells the two arms apart"
    );
}

/// A hand `drop` inside a branch releases, and the `return` that follows it in
/// the same arm releases again behind the flag the `drop` set, so it frees
/// nothing more at run time.
#[test]
fn test_explicit_drop_in_a_branch_releases_again_only_behind_its_flag() {
    let program = analyze_code_uninlined(
        "
fn dropThen(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 1;
    if (c) { drop a; return 0; }
    return 1;
}
",
    );
    let f = user_fn(&program, "dropThen");
    let a = local_named(f, "a");
    assert_eq!(
        releases_in(&first_if(f).then_block),
        vec![a, a],
        "the drop releases the array; the return after it releases behind the flag"
    );
    assert!(
        f.locals
            .iter()
            .any(|local| local.name.starts_with("__moved$")),
        "the path that skips the branch is told apart by a flag"
    );
}
