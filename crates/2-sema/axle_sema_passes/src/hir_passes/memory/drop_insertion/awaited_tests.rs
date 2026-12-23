//! The awaiter's release of an awaited value, read off real front-end output:
//! granted under the proof a direct call's result is released under, refused
//! for a launch that may hand back an alias.

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::ArrayElementCleanup;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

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
    var f : Future<Node> = spawn fresh(7, ctr);
    var n : Node = await f;
    return n.v;
}
fn main() : i32 { return consume(share new Counter()) - 7; }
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
    var f : Future<Node> = spawn child(h);
    var n : Node = await f;
    return n.v + h.n.v;
}
fn main() : i32 { return consume(share new Counter()) - 6; }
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
    var n : Node = await f;
    return n.v;
}
fn main() : i32 {
    let ctr : Shared<Counter> = share new Counter();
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

/// A holder whose `Future` field is only ever given a launch: the value awaited
/// through the field is its awaiter's, as through a local handle.
const FIELD_CONSUMER: &str = "class Slot { pub(file) f : Future<Node>; constructor() {} }
fn consume(ctr : Shared<Counter>) : i32 {
    var s : Slot = new Slot();
    s.f = spawn fresh(7, ctr);
    let p : Node = await s.f;
    return p.v;
}
fn main() : i32 { return consume(share new Counter()) - 7; }
";

/// Every store into the field is a launch, so the awaiter of the field owns the
/// value. Reddens when the `Field` arm of `ResultProofs::summarise` stops
/// reading the field fact: the count falls to 0.
#[test]
fn test_drop_insertion_awaited_field_stored_only_from_launches_is_released() {
    let released = object_releases(FIELD_CONSUMER, "consume", "p");
    assert_eq!(released, 1, "every store into the field is a proven launch");
}

/// One store from a parameter makes the field unproven for every reader: that
/// handle may name a launch whose value another owner releases. The rebinding
/// function is called, so the pass reaches it.
#[test]
fn test_drop_insertion_awaited_field_with_a_store_from_a_parameter_is_not_released() {
    let released = object_releases(
        "class Slot { pub(file) f : Future<Node>; constructor() {} }
fn rebind(mut s : Slot, f : Future<Node>) : void { s.f = f; }
fn consume(ctr : Shared<Counter>) : i32 {
    var s : Slot = new Slot();
    s.f = spawn fresh(7, ctr);
    let p : Node = await s.f;
    rebind(mut s, spawn fresh(8, ctr));
    return p.v;
}
fn main() : i32 { return consume(share new Counter()) - 7; }
",
        "consume",
        "p",
    );
    assert_eq!(released, 0, "an unproven store leaves the field unproven");
}

/// What the release of the array `name` in `consumer` does with its slots.
fn array_cleanup(source: &str, consumer: &str, name: &str) -> Option<ArrayElementCleanup> {
    let program = tests::analyze_code_uninlined(source);
    let f = function(&program, consumer);
    let target = local(f, name);
    releases(f).into_iter().find_map(|kind| match kind {
        HirStmtKind::FreeArray {
            ptr,
            element_cleanup,
        } if names(&ptr, target) => Some(element_cleanup),
        _ => None,
    })
}

/// The element cleanup of the `string[]` a `Future::all` join binds in `joined`.
fn joined_string_cleanup(source: &str) -> Option<ArrayElementCleanup> {
    array_cleanup(source, "joined", "r")
}

/// `await Future::all(..)` over tasks proven to mint their strings owns every string in
/// its result: the array's teardown frees each one.
#[test]
fn test_drop_insertion_join_of_owned_strings_frees_each_slot() {
    let cleanup = joined_string_cleanup(
        "fn word(i : i32) : string { return \"w\" + \"x\"; }
fn joined() : i32 {
    let fs : Future<string>[] = [ spawn word(1), spawn word(2) ];
    let r : string[] = await Future::all(fs);
    return r.length as i32;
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
    var n : Named = makeNamed();
    let fs : Future<string>[] = [ spawn nameOf(n) ];
    let r : string[] = await Future::all(fs);
    return (r.length + n.s.length) as i32;
}
fn main() : i32 { return joined() - 3; }
",
    );
    assert_ne!(cleanup, Some(ArrayElementCleanup::FreeString));
}

/// How many times `main` releases what `relay`, written as `body`, returned.
fn relayed_releases(parameters: &str, body: &str, call: &str) -> usize {
    object_releases(
        &format!(
            "fn lent(h : Shared<Holder>) : Node {{ return h.n; }}
fn relay({parameters}) : Node {{ {body} }}
fn main() : i32 {{
    let ctr : Shared<Counter> = share new Counter();
    let got : Node = {call};
    return got.v - got.v;
}}
"
        ),
        "main",
        "got",
    )
}

/// A handle named before it is awaited hands over what its launch does, through
/// a copy, a second launch in the same local and a deadline alike.
#[test]
fn test_drop_insertion_a_value_awaited_from_a_kept_handle_is_handed_over() {
    for body in [
        "let h : Future<Node> = spawn fresh(1, ctr); return await h;",
        "let a : Future<Node> = spawn fresh(1, ctr); let b : Future<Node> = a; return await b;",
        "let h : Future<Node> = spawn fresh(1, ctr); let n : Node = await h; return n;",
        "var h : Future<Node> = spawn fresh(1, ctr); await h; h = spawn fresh(2, ctr); return await h;",
        "return await spawn fresh(1, ctr);",
    ] {
        let released = relayed_releases("ctr : Shared<Counter>", body, "relay(ctr)");
        assert_eq!(released, 1, "{body}");
    }
}

/// One launch that lends its value, or one handle from elsewhere, leaves the
/// result to whoever owns it.
#[test]
fn test_drop_insertion_a_value_awaited_from_an_unproven_handle_is_not_handed_over() {
    for (parameters, body, call) in [
        (
            "h : Shared<Holder>",
            "let f : Future<Node> = spawn lent(h); return await f;",
            "relay(share makeHolder(ctr))",
        ),
        (
            "h : Shared<Holder>, ctr : Shared<Counter>",
            "var f : Future<Node> = spawn fresh(1, ctr); if (h.n.v > 0) { f = spawn lent(h); } return await f;",
            "relay(share makeHolder(ctr), ctr)",
        ),
        (
            "f : Future<Node>",
            "return await f;",
            "relay(spawn fresh(1, ctr))",
        ),
    ] {
        assert_eq!(relayed_releases(parameters, body, call), 0, "{body}");
    }
}

/// What the release of `got` in `consume`, written as `body`, does with its slots.
fn awaited_array_cleanup(parameters: &str, body: &str, call: &str) -> Option<ArrayElementCleanup> {
    array_cleanup(
        &format!(
            "{HOLDER}fn pair(ctr : Shared<Counter>) : Node[] {{ return [ new Node(1, ctr), new Node(2, ctr) ]; }}
fn held(h : Shared<Holder>) : Node {{ return h.n; }}
fn lent(h : Shared<Holder>) : Node[] {{ return [ held(h) ]; }}
fn relay(ctr : Shared<Counter>) : Node[] {{ let h = spawn pair(ctr); return await h; }}
fn consume({parameters}) : i64 {{ {body} return got.length; }}
fn main() : i32 {{
    let ctr : Shared<Counter> = share new Counter();
    return {call} as i32;
}}
"
        ),
        "consume",
        "got",
    )
}

fn releases_objects(cleanup: &Option<ArrayElementCleanup>) -> bool {
    matches!(cleanup, Some(ArrayElementCleanup::DtorThenFree(_)))
}

/// The slots of an awaited array are released with it wherever the handle was
/// kept: a local, a copy, a second launch, an array of handles, a deadline, and a
/// function that awaited one and returned the result.
#[test]
fn test_drop_insertion_an_array_awaited_from_a_kept_handle_releases_its_slots() {
    for body in [
        "let got : Node[] = await spawn pair(ctr);",
        "let h = spawn pair(ctr); let got : Node[] = await h;",
        "let a = spawn pair(ctr); let b = a; let got : Node[] = await b;",
        "var h = spawn pair(ctr); await h; h = spawn relay(ctr); let got : Node[] = await h;",
        "let hs = [ spawn pair(ctr), spawn relay(ctr) ]; let got : Node[] = await hs[0];",
        "let h = spawn pair(ctr); let got : Node[] = await h.timeout(1000);",
        "let got : Node[] = relay(ctr);",
    ] {
        let cleanup = awaited_array_cleanup("ctr : Shared<Counter>", body, "consume(ctr)");
        assert!(releases_objects(&cleanup), "{body}: {cleanup:?}");
    }
}

/// One launch behind the handle that lends a slot, or a handle from elsewhere,
/// leaves every slot to its owner. An array of arrays joined from launches is
/// not one launch's array.
#[test]
fn test_drop_insertion_an_array_awaited_from_an_unproven_handle_keeps_its_slots() {
    for (parameters, body, call) in [
        (
            "h : Shared<Holder>",
            "let f = spawn lent(h); let got : Node[] = await f;",
            "consume(share makeHolder(ctr))",
        ),
        (
            "h : Shared<Holder>, ctr : Shared<Counter>",
            "var f = spawn pair(ctr); if (h.n.v > 0) { f = spawn lent(h); } let got : Node[] = await f;",
            "consume(share makeHolder(ctr), ctr)",
        ),
        (
            "h : Shared<Holder>, ctr : Shared<Counter>",
            "let fs = [ spawn pair(ctr), spawn lent(h) ]; let got : Node[] = await fs[0];",
            "consume(share makeHolder(ctr), ctr)",
        ),
        (
            "f : Future<Node[]>",
            "let got : Node[] = await f;",
            "consume(spawn pair(ctr))",
        ),
    ] {
        let cleanup = awaited_array_cleanup(parameters, body, call);
        assert!(!releases_objects(&cleanup), "{body}: {cleanup:?}");
    }
}
