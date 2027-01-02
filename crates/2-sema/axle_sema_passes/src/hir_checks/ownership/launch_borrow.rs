//! **E0509** — a borrowed object handed to a thread or task.
//!
//! A launch outlives the call that made it: the worker reads its arguments for
//! as long as it runs, which may be longer than the frame that owns them. So an
//! object it is given must not depend on that frame — a `Shared<T>` or
//! `Weak<T>` (the task keeps a count of its own), an `own` hand-over (the task
//! becomes the only owner), or a value with no storage behind it. An object the
//! launching function only *borrows* is none of these: the caller keeps and
//! releases it, whatever the task is still doing.
//!
//! ```text
//!  fn start(b : Box) {
//!      spawn read(b.cell)          refused: `b` releases its cell
//!      spawn read(b.get())         refused: the same cell, behind a method
//!      spawn read(b.cells[0])      refused: `b.cells` releases it
//!      spawn read(b.get().clone()) accepted: a new object, the task's own
//!  }
//! ```
//!
//! What an argument names of a borrowed object is read from [`BorrowedValues`], which
//! follows fields, slots, calls, choices and locals. Its type decides what counts as an
//! object ([`HirProgram::is_launch_object`]): a scalar, a `string`, a value struct, a
//! counted handle and a stdlib handle are copied or counted and stay legal.
//!
//! Which way it errs: a field of an object the frame itself owns (`job.state`
//! for a local `job`) is accepted: the frame owns it and the launch's handover
//! decides its fate. Only an object whose owner is somebody else is refused. The object
//! of a `Shared<T>` is accepted the same way: its handles decide when it goes.
//!
//! The sibling of `borrow_escape` (E0513), which refuses a borrow that leaves
//! through a return or a store; a launch is a third way out. The address of a
//! caller local (`spawn f(&x)`) is the builder's own refusal, upstream.
//!
//! Entry: the HIR is built. Exit: every launch argument naming a borrowed
//! object has surfaced E0509.

use axle_hir::expr::{HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::HirVisit;

use axle_sema_facts::ownership::retention::lent_results::LentResults;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::borrowed_values::{Borrowed, BorrowedValues};
use super::place_aliases::{AliasWalk, PlaceAliases};
use crate::error::SemanticError;

/// Refuse every borrowed object `f` hands to a launch.
pub(crate) fn check_function(
    program: &HirProgram,
    facts: &OwnershipFacts,
    lent_results: &LentResults,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let mut params = f.params.iter();
    if params.all(|param| param.ownership.retains_argument()) {
        return;
    }
    let mut visitor = LaunchBorrow {
        program,
        values: BorrowedValues::of(f, facts, lent_results),
        errors,
    };
    visitor.visit_block(&f.body);
}

struct LaunchBorrow<'a> {
    program: &'a HirProgram,
    values: BorrowedValues<'a>,
    errors: &'a mut Vec<SemanticError>,
}

impl LaunchBorrow<'_> {
    /// E0509 for each argument of `spawn` that is a borrowed object.
    fn refuse_borrowed_arguments(&mut self, spawn: &HirSpawn) {
        for arg in spawn.launch_args() {
            if !self.program.is_launch_object(&arg.ty) {
                continue;
            }
            let named = self.values.named_by(arg);
            let mut places = named.iter().map(Borrowed::place);
            if let Some(place) = places.find(|place| place.is_kept_by_the_caller()) {
                let path = place.spelled(self.program);
                let refusal =
                    SemanticError::launch_argument_borrowed(&path, &place.owner, arg.span);
                self.errors.push(refusal);
            }
        }
    }
}

impl AliasWalk for LaunchBorrow<'_> {
    type Place = Borrowed;

    fn aliases(&mut self) -> &mut PlaceAliases<Borrowed> {
        &mut self.values.aliases
    }

    fn diagnostics(&mut self) -> Option<&mut Vec<SemanticError>> {
        Some(&mut *self.errors)
    }
}

impl HirVisit for LaunchBorrow<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.walk_tracked_stmt(stmt);
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.values.record_declaration(decl);
        }
    }

    /// The operands are walked first: a block among them binds names its value reads.
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.walk_tracked_expr(expr);
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            self.refuse_borrowed_arguments(spawn);
        }
        if let HirExprKind::Assign(store) = &expr.kind {
            self.values.record_store(store);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    /// The objects every fixture launches over, and the readers that take them.
    const PRELUDE: &str = r#"
use std::concurrent::{CountDownLatch, Thread};
use std::lang::IllegalStateException;

class Node {
    pub n : i64;

    Node(n : i64) {
        self.n = n;
    }

    pub fn get(self) : i64 {
        return self.n;
    }
}

fn read(h : Node) : i64 {
    return h.n;
}

fn readShared(h : Shared<Node>) : i64 {
    return h.n;
}

fn readAll(xs : i64[]) : i64 {
    return xs[0];
}

fn tick(latch : CountDownLatch) : i32 {
    latch.countDown();
    return 0;
}

fn touch(n : i64) : i64 {
    return n;
}
"#;

    fn with_prelude(body: &str) -> String {
        format!("{PRELUDE}{body}")
    }

    fn refused(body: &str) -> Vec<ErrorCode> {
        refusals(&with_prelude(body))
    }

    fn is_accepted(body: &str) -> bool {
        accepts(&with_prelude(body))
    }

    const BORROWED_PARAMETER: &str = r#"
fn start(h : Node) : Future<i64> {
    return spawn read(h);
}

fn main() : i32 {
    let h : Node = new Node(1);
    let f : Future<i64> = start(h);
    let v : i64 = await f;
    return 0;
}
"#;

    const MUT_PARAMETER: &str = r#"
fn start(mut h : Node) : Future<i64> {
    h.n = 2;
    return spawn read(h);
}

fn main() : i32 {
    return 0;
}
"#;

    const BORROWED_ARRAY_PARAMETER: &str = r#"
fn start(xs : i64[]) : Future<i64> {
    return spawn readAll(xs);
}

fn main() : i32 {
    return 0;
}
"#;

    const BORROWED_FIELD: &str = r#"
class Holder {
    pub node : Node;

    Holder(own n : Node) {
        self.node = n;
    }

    pub fn go(self) : Future<i64> {
        return spawn read(self.node);
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const NESTED_FIELD: &str = r#"
class Holder {
    pub node : Node;

    Holder(own n : Node) {
        self.node = n;
    }
}

class Outer {
    pub inner : Holder;

    Outer(own h : Holder) {
        self.inner = h;
    }

    pub fn go(self) : Future<i64> {
        return spawn read(self.inner.node);
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const METHOD_RECEIVER: &str = r#"
class Boxed {
    pub n : i64;

    Boxed(n : i64) {
        self.n = n;
    }

    pub fn get(self) : i64 {
        return self.n;
    }

    pub fn go(self) : Future<i64> {
        return spawn self.get();
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const ALIAS_OF_A_FIELD: &str = r#"
class Holder {
    pub node : Node;

    Holder(own n : Node) {
        self.node = n;
    }

    pub fn go(self) : i64 {
        let alias : Node = self.node;
        let f : Future<i64> = spawn read(alias);
        return await f;
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const THREAD_RUN_BORROWED: &str = r#"
fn work(h : Node) : void {
    let v : i64 = h.n;
}

fn start(h : Node) : void {
    try {
        let t : Thread = Thread::run(work, h);
    } catch e : IllegalStateException {
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const THREAD_CREATE_BORROWED: &str = r#"
fn work(h : Node) : void {
    let v : i64 = h.n;
}

fn start(h : Node) : void {
    let t : Thread = Thread::create(work, h);
}

fn main() : i32 {
    return 0;
}
"#;

    #[test]
    fn test_launch_borrow_borrowed_parameter_is_e0509() {
        assert_eq!(refused(BORROWED_PARAMETER), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_mut_parameter_is_e0509() {
        assert_eq!(refused(MUT_PARAMETER), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_borrowed_array_parameter_is_e0509() {
        assert_eq!(refused(BORROWED_ARRAY_PARAMETER), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_field_of_the_receiver_is_e0509() {
        assert_eq!(refused(BORROWED_FIELD), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_nested_field_of_the_receiver_is_e0509() {
        assert_eq!(refused(NESTED_FIELD), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_method_receiver_is_e0509() {
        assert_eq!(refused(METHOD_RECEIVER), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_local_bound_to_a_borrowed_field_is_e0509() {
        assert_eq!(refused(ALIAS_OF_A_FIELD), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_thread_run_of_a_borrowed_parameter_is_e0509() {
        assert_eq!(refused(THREAD_RUN_BORROWED), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_thread_create_of_a_borrowed_parameter_is_e0509() {
        assert_eq!(refused(THREAD_CREATE_BORROWED), vec![ErrorCode::E0509]);
    }

    const SHARED_PARAMETER: &str = r#"
fn start(h : Shared<Node>) : Future<i64> {
    return spawn readShared(h);
}

fn main() : i32 {
    let h : Shared<Node> = share new Node(1);
    let f : Future<i64> = start(h);
    let v : i64 = await f;
    return 0;
}
"#;

    const OWN_PARAMETER: &str = r#"
fn start(own h : Node) : Future<i64> {
    return spawn read(h);
}

fn main() : i32 {
    let h : Node = new Node(1);
    let f : Future<i64> = start(own h);
    let v : i64 = await f;
    return 0;
}
"#;

    const SHARED_FIELD: &str = r#"
class Holder {
    pub node : Shared<Node>;

    Holder(n : Shared<Node>) {
        self.node = n;
    }

    pub fn go(self) : Future<i64> {
        return spawn readShared(self.node);
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const SCALAR_AND_HANDLE_PARAMETERS: &str = r#"
fn start(n : i64, latch : CountDownLatch) : Future<i32> {
    let a : Future<i64> = spawn touch(n);
    return spawn tick(latch);
}

fn main() : i32 {
    return 0;
}
"#;

    const OWNED_LOCAL_AND_FRESH_OBJECT: &str = r#"
fn main() : i32 {
    let h : Node = new Node(1);
    let f : Future<i64> = spawn read(h);
    let g : Future<i64> = spawn read(new Node(2));
    let a : i64 = await f;
    let b : i64 = await g;
    return 0;
}
"#;

    const FIELD_OF_AN_OWNED_LOCAL: &str = r#"
class Holder {
    pub node : Node;

    Holder(own n : Node) {
        self.node = n;
    }
}

fn main() : i32 {
    let holder : Holder = new Holder(new Node(1));
    let f : Future<i64> = spawn read(holder.node);
    let a : i64 = await f;
    return 0;
}
"#;

    const OWN_RECEIVER: &str = r#"
class Boxed {
    pub n : i64;

    Boxed(n : i64) {
        self.n = n;
    }

    pub fn get(self) : i64 {
        return self.n;
    }

    pub fn go(own self) : Future<i64> {
        return spawn self.get();
    }
}

fn main() : i32 {
    return 0;
}
"#;

    #[test]
    fn test_launch_borrow_shared_parameter_is_accepted() {
        assert!(
            is_accepted(SHARED_PARAMETER),
            "{:?}",
            refused(SHARED_PARAMETER)
        );
    }

    #[test]
    fn test_launch_borrow_own_parameter_is_accepted() {
        assert!(is_accepted(OWN_PARAMETER), "{:?}", refused(OWN_PARAMETER));
    }

    #[test]
    fn test_launch_borrow_shared_field_of_the_receiver_is_accepted() {
        assert!(is_accepted(SHARED_FIELD), "{:?}", refused(SHARED_FIELD));
    }

    #[test]
    fn test_launch_borrow_scalar_and_handle_parameters_are_accepted() {
        assert!(
            is_accepted(SCALAR_AND_HANDLE_PARAMETERS),
            "{:?}",
            refused(SCALAR_AND_HANDLE_PARAMETERS)
        );
    }

    #[test]
    fn test_launch_borrow_owned_local_and_fresh_object_are_accepted() {
        assert!(
            is_accepted(OWNED_LOCAL_AND_FRESH_OBJECT),
            "{:?}",
            refused(OWNED_LOCAL_AND_FRESH_OBJECT)
        );
    }

    #[test]
    fn test_launch_borrow_field_of_an_owned_local_is_accepted() {
        assert!(
            is_accepted(FIELD_OF_AN_OWNED_LOCAL),
            "{:?}",
            refused(FIELD_OF_AN_OWNED_LOCAL)
        );
    }

    #[test]
    fn test_launch_borrow_own_receiver_is_accepted() {
        assert!(is_accepted(OWN_RECEIVER), "{:?}", refused(OWN_RECEIVER));
    }

    /// Every way to reach a part of a borrowed `b`, and what the function makes itself.
    const PARTS: &str = r#"
class Box {
    pub node : Node;
    pub nodes : Node[];
    pub counted : Shared<Node>;

    Box() {
        self.node = new Node(1);
        self.nodes = [new Node(2)];
        self.counted = share new Node(3);
    }

    pub fn get(self) : Node { return self.node; }
    pub fn again(self) : Node { return self.get(); }
    pub fn first(self) : Node { return self.nodes[0]; }
    pub fn all(self) : Node[] { return self.nodes; }
    pub fn handle(self) : Shared<Node> { return self.counted; }
    pub fn made(self) : Node { return new Node(self.node.n); }
}

struct Pair { pub lent : Node; pub made : Node; }

fn held(b : Box) : Node { return b.node; }
fn either(b : Box, k : bool) : Node { return k ? b.node : new Node(4); }
fn copied(n : Node) : Node { return new Node(n.n); }
fn readFirst(nodes : Node[]) : i64 { return nodes[0].n; }
"#;

    /// A function that borrows `b` and runs `body`.
    fn borrowing(body: &str) -> String {
        format!("{PARTS}fn job(b : Box, k : bool) : i64 {{ {body} }}")
    }

    fn assert_each_is_refused(bodies: &[&str]) {
        for body in bodies {
            assert_eq!(refused(&borrowing(body)), [ErrorCode::E0509], "{body}");
        }
    }

    fn assert_each_is_accepted(bodies: &[&str]) {
        for body in bodies {
            let source = borrowing(body);
            assert!(is_accepted(&source), "{body}: {:?}", refused(&source));
        }
    }

    #[test]
    fn test_launch_borrow_part_handed_back_by_a_call_is_e0509() {
        assert_each_is_refused(&[
            "let t = spawn read(b.get()); return await t;",
            "let t = spawn read(b.again()); return await t;",
            "let t = spawn read(held(b)); return await t;",
            "let t = spawn read(either(b, k)); return await t;",
            "let t = spawn read(b.first()); return await t;",
            "return await spawn read(b.get());",
            "let t = spawn readFirst(b.all()); return await t;",
        ]);
    }

    #[test]
    fn test_launch_borrow_slot_of_a_borrowed_array_is_e0509() {
        assert_each_is_refused(&[
            "let t = spawn read(b.nodes[0]); return await t;",
            "let t = spawn read(b.all()[0]); return await t;",
            "var s : i64 = 0; for (n of b.nodes) { let t = spawn read(n); s += await t; } return s;",
        ]);
    }

    #[test]
    fn test_launch_borrow_part_reached_through_a_local_is_e0509() {
        assert_each_is_refused(&[
            "let n = b.get(); let t = spawn read(n); return await t;",
            "let c = b; let t = spawn read(c.get()); return await t;",
            "let n = b.get(); let m = n; let t = spawn read(m); return await t;",
            "var n = new Node(5); if (k) { n = b.get(); } let t = spawn read(n); return await t;",
        ]);
    }

    /// What holds a borrowed object is followed member by member.
    #[test]
    fn test_launch_borrow_part_put_in_a_literal_is_e0509() {
        assert_each_is_refused(&[
            "let p = Pair { lent: b.node, made: new Node(5) }; let t = spawn read(p.lent); return await t;",
            "let p = (new Node(5), b.node); let t = spawn read(p.1); return await t;",
            "let a : Node[] = [b.get()]; let t = spawn read(a[0]); return await t;",
            "let a : Node[] = [b.get()]; let t = spawn readFirst(a); return await t;",
            "let p = (Pair { lent: b.node, made: new Node(5) }, 1); let t = spawn read(p.0.lent); return await t;",
        ]);
    }

    #[test]
    fn test_launch_borrow_value_made_beside_a_borrowed_one_is_accepted() {
        assert_each_is_accepted(&[
            "let p = Pair { lent: b.node, made: new Node(5) }; let t = spawn read(p.made); return await t;",
            "let p = (new Node(5), b.node); let t = spawn read(p.0); return await t;",
            "let p = (Pair { lent: b.node, made: new Node(5) }, 1); let t = spawn read(p.0.made); return await t;",
            "let a : i64[] = [b.node.n, b.get().n]; let t = spawn readAll(a); return await t;",
            "var n = b.get(); n = new Node(5); let t = spawn read(n); return await t;",
        ]);
    }

    /// A copy is the task's own, a count keeps the object alive, a number names nothing.
    #[test]
    fn test_launch_borrow_copy_count_or_number_out_of_a_borrow_is_accepted() {
        assert_each_is_accepted(&[
            "let t = spawn read(b.made()); return await t;",
            "let t = spawn read(copied(b.get())); return await t;",
            "let t = spawn readShared(b.handle()); return await t;",
            "let t = spawn readShared(b.counted); return await t;",
            "let t = spawn touch(b.get().n); return await t;",
        ]);
    }

    #[test]
    fn test_launch_borrow_part_of_an_object_the_function_owns_is_accepted() {
        assert_each_is_accepted(&[
            "let c = new Box(); let t = spawn read(c.get()); return await t;",
            "let c = new Box(); let t = spawn read(c.nodes[0]); return await t;",
        ]);
        let given = format!(
            "{PARTS}fn job(own b : Box) : i64 {{ let t = spawn read(b.get()); return await t; }}"
        );
        assert!(is_accepted(&given), "{:?}", refused(&given));
    }

    /// A walk down a list settles: the place is not spelled longer at each turn.
    #[test]
    fn test_launch_borrow_walk_down_a_borrowed_list_is_e0509_once() {
        let source = r#"
class Link { pub n : i64; pub next : Link | null; Link(n : i64) { self.n = n; self.next = null; } }
fn readLink(l : Link) : i64 { return l.n; }
fn walk(first : Link) : i64 {
    var at : Link | null = first;
    var sum : i64 = 0;
    while (at != null) {
        let t = spawn readLink(at);
        sum += await t;
        at = at.next;
    }
    return sum;
}
"#;
        assert_eq!(refused(source), [ErrorCode::E0509]);
    }
}
