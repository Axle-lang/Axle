//! The awaiter's release of an awaited value, read off real front-end output:
//! granted under the proof a direct call's result is released under, refused
//! for a launch that may hand back an alias.

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{
    ArrayElementCleanup, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind,
    LocalId,
};

use crate::tests;

const HOLDER: &str = "class Counter { pub(file) hits : i32; constructor() { self.hits = 0; } }
class Node {
    pub(file) v : i32;
    c           : Shared<Counter>;
    constructor(v : i32, ctr : Shared<Counter>) { self.v = v; self.c = ctr; }
    drop() { self.c.hits = self.c.hits + 1; }
}
class Holder {
    pub(file) n : Node;
    constructor(own n : Node) { self.n = n; }
}
fn child(h : Holder) : Node { return h.n; }
fn fresh(v : i32, ctr : Shared<Counter>) : Node { return new Node(v, ctr); }
fn makeHolder(ctr : Shared<Counter>) : Holder { return new Holder(new Node(3, ctr)); }
";

fn function<'p>(program: &'p HirProgram, name: &str) -> &'p HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .expect("the fixture declares the function")
}

fn local(f: &HirFunction, name: &str) -> LocalId {
    f.locals
        .iter()
        .find(|l| l.name == name)
        .expect("the fixture declares the local")
        .id
}

/// Every object and array release statement in `f`, nested blocks included.
fn releases(f: &HirFunction) -> Vec<HirStmtKind> {
    struct Collect(Vec<HirStmtKind>);
    impl HirVisit for Collect {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if matches!(
                stmt.kind,
                HirStmtKind::DropOwnedObject { .. } | HirStmtKind::FreeArray { .. }
            ) {
                self.0.push(stmt.kind.clone());
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut collect = Collect(Vec::new());
    collect.visit_block(&f.body);
    collect.0
}

fn names(ptr: &HirExpr, local: LocalId) -> bool {
    matches!(ptr.kind, HirExprKind::Local(id) if id == local)
}

/// How many `DropOwnedObject` statements release `name` in `consumer`.
fn object_releases(source: &str, consumer: &str, name: &str) -> usize {
    let program = tests::analyze_code_uninlined(&format!("{HOLDER}{source}"));
    let f = function(&program, consumer);
    let target = local(f, name);
    releases(f)
        .iter()
        .filter(
            |kind| matches!(kind, HirStmtKind::DropOwnedObject { ptr, .. } if names(ptr, target)),
        )
        .count()
}

/// A task whose target makes the object hands it to its awaiter, which owes
/// its release.
#[test]
fn test_drop_insertion_awaited_fresh_value_is_released_by_its_awaiter() {
    let released = object_releases(
        "fn consume(ctr : Shared<Counter>) : i32 {
    let mut f : Future<Node> = spawn fresh(7, ctr);
    let mut n : Node = await f;
    return n.v;
}
fn main() : i32 { return consume(new shared Counter()) - 7; }
",
        "consume",
        "n",
    );
    assert_eq!(released, 1, "the awaiter owns a fresh task value");
}

/// A task whose target hands back a field of its argument resolves to an
/// object the holder still owns; the awaiter releasing it is the second
/// release of one object.
#[test]
fn test_drop_insertion_awaited_alias_is_left_to_its_owner() {
    let released = object_releases(
        "fn consume(ctr : Shared<Counter>) : i32 {
    let h : Holder = makeHolder(ctr);
    let mut f : Future<Node> = spawn child(h);
    let mut n : Node = await f;
    return n.v + h.n.v;
}
fn main() : i32 { return consume(new shared Counter()) - 6; }
",
        "consume",
        "n",
    );
    assert_eq!(released, 0, "an awaited alias is its holder's to release");
}

/// A handle that arrives as a parameter names no launch the awaiter can see.
#[test]
fn test_drop_insertion_awaited_handle_from_a_parameter_is_not_released() {
    let released = object_releases(
        "fn consume(f : Future<Node>) : i32 {
    let mut n : Node = await f;
    return n.v;
}
fn main() : i32 {
    let ctr : Shared<Counter> = new shared Counter();
    return consume(spawn fresh(7, ctr)) - 7;
}
",
        "consume",
        "n",
    );
    assert_eq!(
        released, 0,
        "an unproven handle's value is not the awaiter's"
    );
}

/// The element cleanup of the `string[]` an `await all` binds in `joined`.
fn joined_string_cleanup(source: &str) -> Option<ArrayElementCleanup> {
    let program = tests::analyze_code_uninlined(source);
    let f = function(&program, "joined");
    let target = local(f, "r");
    releases(f).into_iter().find_map(|kind| match kind {
        HirStmtKind::FreeArray {
            ptr,
            element_cleanup,
        } if names(&ptr, target) => Some(element_cleanup),
        _ => None,
    })
}

/// `await all` over tasks proven to mint their strings owns every string in
/// its result: the array's teardown frees each one.
#[test]
fn test_drop_insertion_join_of_owned_strings_frees_each_slot() {
    let cleanup = joined_string_cleanup(
        "fn word(i : i32) : string { return \"w\" + \"x\"; }
fn joined() : i32 {
    let fs : Future<string>[] = [ spawn word(1), spawn word(2) ];
    let r : string[] = await all fs;
    return r.length;
}
fn main() : i32 { return joined() - 2; }
",
    );
    assert_eq!(cleanup, Some(ArrayElementCleanup::FreeString));
}

/// A child whose target returns a string its argument holds fills a slot the
/// holder still owns: the slots are left alone.
#[test]
fn test_drop_insertion_join_of_borrowed_strings_leaves_its_slots() {
    let cleanup = joined_string_cleanup(
        "class Named { pub(file) s : string; constructor(s : string) { self.s = s; } }
fn nameOf(n : Named) : string { return n.s; }
fn makeNamed() : Named { return new Named(\"a\" + \"b\"); }
fn joined() : i32 {
    let mut n : Named = makeNamed();
    let fs : Future<string>[] = [ spawn nameOf(n) ];
    let r : string[] = await all fs;
    return r.length + n.s.length;
}
fn main() : i32 { return joined() - 3; }
",
    );
    assert_ne!(cleanup, Some(ArrayElementCleanup::FreeString));
}
