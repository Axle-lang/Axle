//! Which scope releases an argument handed to a task whose result
//! may name it, read off a program the real front end produced.
//!
//! The end-to-end sample
//! `concurrency/waiting_function_returning_a_view_of_its_argument_releases_both.axle`
//! counts allocations at run time; counting the releases the pass emitted is
//! the observation that names which door lost the release.

use axle_hir_core::verdict::AllocEscape;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

use super::{analyze_code, count_stmts, user_fn};

/// How many object releases the named function's body carries.
fn object_releases(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        matches!(
            kind,
            HirStmtKind::DropOwnedObject { .. } | HirStmtKind::StackDtor { .. }
        )
    })
}

/// How many object allocations of the named function its frame owns while
/// keeping them off the stack: the verdict the escape walk stamps on an
/// argument an awaited call leaves with its caller.
fn frame_owned_off_the_stack(program: &HirProgram, function: &str) -> usize {
    struct Count {
        allocations: usize,
    }
    impl HirVisit for Count {
        fn visit_expr(&mut self, expr: &HirExpr) {
            let frame_owned = matches!(
                &expr.kind,
                HirExprKind::HeapAlloc(alloc) if alloc.escape == AllocEscape::OutlivesItsSlot
            );
            self.allocations += usize::from(frame_owned);
            visitor::walk_hir_expr(self, expr);
        }
    }
    let mut count = Count { allocations: 0 };
    visitor::walk_hir_block(&mut count, &user_fn(program, function).body);
    count.allocations
}

/// A callee that hands back a view of its argument, written once as a
/// body that waits and once as one that does not, and a callee that returns a scalar read out
/// of it.
const VIEWS: &str = "class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
class Holder {
    pub node : Node;
    constructor(own node : Node) { self.node = node; }
}
fn viewWaiting(h : Holder) : Node {
    sleep(1);
    return h.node;
}
fn viewSync(h : Holder) : Node {
    return h.node;
}
fn scalarWaiting(h : Holder) : i32 {
    sleep(1);
    return h.node.v;
}
fn scalarSync(h : Holder) : i32 {
    return h.node.v;
}
fn namedWaiting() : i32 {
    let h : Holder = new Holder(new Node(1));
    let n : Node = await spawn viewWaiting(h);
    return n.v;
}
fn namedSync() : i32 {
    let h : Holder = new Holder(new Node(1));
    let n : Node = viewSync(h);
    return n.v;
}
fn freshWaiting() : i32 {
    let n : Node = await spawn viewWaiting(new Holder(new Node(2)));
    return n.v;
}
fn freshSync() : i32 {
    let n : Node = viewSync(new Holder(new Node(2)));
    return n.v;
}
fn scalarNamedWaiting() : i32 {
    let h : Holder = new Holder(new Node(3));
    return await spawn scalarWaiting(h);
}
fn scalarNamedSync() : i32 {
    let h : Holder = new Holder(new Node(3));
    return scalarSync(h);
}
fn scalarStored() : i32 {
    let h : Holder = new Holder(new Node(3));
    let f : Future<i32> = spawn scalarWaiting(h);
    return await f;
}
";

/// The view's callee, for the fixtures below that each hold one caller.
const VIEW_CALLEE: &str = "class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
class Holder {
    pub node : Node;
    constructor(own node : Node) { self.node = node; }
}
fn viewWaiting(h : Holder) : Node {
    sleep(1);
    return h.node;
}
";

/// The future stored in a local and awaited by a later statement.
const STORED: &str = "fn storedWaiting() : i32 {
    let h : Holder = new Holder(new Node(4));
    let f : Future<Node> = spawn viewWaiting(h);
    let n : Node = await f;
    return n.v;
}
";

/// The awaited view handed back to the caller's own caller.
const RETURNED: &str = "fn returnedWaiting() : Node {
    let h : Holder = new Holder(new Node(5));
    return await spawn viewWaiting(h);
}
";

/// **An argument the awaited result may name stays with the caller.**
///
/// The frame files no drop for it, so the caller's scope exit is the only
/// release it has: it carries the one the plain twin carries. Reading the
/// argument as kept by the callee at the position door while the release door
/// reads it as the caller's left the object with no releaser at all.
#[test]
fn test_drop_insertion_awaited_view_of_a_named_argument_releases_it_here() {
    let program = analyze_code(VIEWS).expect("the fixture compiles");
    let plain = object_releases(&program, "namedSync");
    assert!(plain >= 1, "the plain twin releases the holder it built");
    assert_eq!(object_releases(&program, "namedWaiting"), plain);
}

/// The argument is a fresh object nobody names: naming it is what lets the
/// caller release it, as for the plain call.
#[test]
fn test_drop_insertion_awaited_view_of_a_fresh_argument_releases_it_here() {
    let program = analyze_code(VIEWS).expect("the fixture compiles");
    let plain = object_releases(&program, "freshSync");
    assert!(plain >= 1, "the plain twin releases the holder it built");
    assert_eq!(object_releases(&program, "freshWaiting"), plain);
}

/// What the result may name does not move the owner: a call awaited where it
/// is made borrows its argument, whose caller may read it after the wait.
#[test]
fn test_drop_insertion_awaited_scalar_result_releases_its_argument_here() {
    let program = analyze_code(VIEWS).expect("the fixture compiles");
    let plain = object_releases(&program, "scalarNamedSync");
    assert!(plain >= 1, "the plain twin releases the holder it built");
    assert_eq!(object_releases(&program, "scalarNamedWaiting"), plain);
}

/// The control that keeps the ones above from being a blanket release: a
/// stored future's frame takes the argument over, and the caller owes nothing.
#[test]
fn test_drop_insertion_stored_scalar_future_leaves_its_argument_to_the_frame() {
    let program = analyze_code(VIEWS).expect("the fixture compiles");
    assert_eq!(object_releases(&program, "scalarStored"), 0);
}

/// **The argument an awaited view leaves with its caller is the caller's.**
///
/// The escape verdict is what the release side decides the owner from: read
/// as escaping, the holder had no departure to leave by and no release.
#[test]
fn test_escape_view_awaited_in_place_keeps_its_argument_with_the_caller() {
    let program = analyze_code(VIEWS).expect("the fixture compiles");
    assert_eq!(frame_owned_off_the_stack(&program, "namedWaiting"), 1);
}

/// A future stored before it is awaited may still be read by its frame after
/// the caller lets go of the argument, so the argument keeps escaping into the
/// frame; only a call an `await` consumes where it is made lends it back.
#[test]
fn test_escape_view_of_a_stored_future_keeps_its_argument_escaping() {
    let source = format!("{VIEW_CALLEE}{STORED}");
    let program = analyze_code(&source).expect("the fixture compiles");
    assert_eq!(frame_owned_off_the_stack(&program, "storedWaiting"), 0);
}

/// An awaited view returned to the caller's caller takes its argument with it:
/// the awaited value names the holder, so the holder escapes rather than being
/// released under the node handed out.
#[test]
fn test_escape_awaited_view_returned_escapes_its_argument() {
    let source = format!("{VIEW_CALLEE}{RETURNED}");
    let program = analyze_code(&source).expect("the fixture compiles");
    assert_eq!(frame_owned_off_the_stack(&program, "returnedWaiting"), 0);
}
