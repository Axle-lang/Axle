//! The consumer-side proof read back off real front-end output.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::{result_may_borrow_arguments, AwaitedValues, ResultFacts, ResultOwner};
use crate::tests;

const PRELUDE: &str = "class Node {
    pub(file) v : i32;
    constructor(v : i32) { self.v = v; }
}
class Holder {
    pub(file) n : Node;
    constructor(own n : Node) { self.n = n; }
}
fn fresh(v : i32) : Node { return new Node(v); }
fn alias(h : Holder) : Node { return h.n; }
fn makeHolder() : Holder { return new Holder(new Node(3)); }
";

/// The initialiser of the first `let` in `stmts` bound to an awaited value.
fn first_awaited(stmts: &[HirStmt]) -> Option<HirExpr> {
    struct Find(Option<HirExpr>);
    impl HirVisit for Find {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                if let Some(init) = decl.init.as_ref() {
                    if self.0.is_none() && init.awaited_future().is_some() {
                        self.0 = Some(init.clone());
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut find = Find(None);
    stmts.iter().for_each(|stmt| find.visit_stmt(stmt));
    find.0
}

/// Whether the awaited `let` in `consumer` is the awaiter's to release.
fn awaited_is_owned(body: &str, consumer: &str) -> bool {
    let program = tests::analyze_code_uninlined(&format!("{PRELUDE}{body}"));
    let ownership = OwnershipFacts::build(&program);
    let results = ResultFacts::from_stamps(&program);
    let proofs = results.proofs(&ownership);
    let f = program
        .functions
        .iter()
        .find(|f| f.name == consumer)
        .expect("the fixture declares the consumer");
    let init = first_awaited(&f.body.stmts).expect("the consumer binds an awaited value");
    AwaitedValues::of(f, proofs).awaited_owned(&init)
}

/// A handle bound once from a launch of a fresh factory resolves to a value
/// its awaiter owns.
#[test]
fn test_awaited_values_fresh_launch_through_a_local_is_owned() {
    assert!(awaited_is_owned(
        "fn consume() : i32 {
    var f : Future<Node> = spawn fresh(3);
    var n : Node = await f;
    return n.v;
}
fn main() : i32 { return consume() - 3; }
",
        "consume",
    ));
}

/// A launch whose target hands back a field of its argument resolves to an
/// object the argument still owns: the awaiter releasing it is the second
/// release of one object.
#[test]
fn test_awaited_values_alias_launch_is_not_owned() {
    assert!(!awaited_is_owned(
        "fn consume() : i32 {
    let h : Holder = makeHolder();
    var f : Future<Node> = spawn alias(h);
    var n : Node = await f;
    return n.v + h.n.v;
}
fn main() : i32 { return consume() - 6; }
",
        "consume",
    ));
}

/// A handle that arrives as a parameter names no launch this function can
/// see, whatever launched it.
#[test]
fn test_awaited_values_handle_from_a_parameter_is_not_owned() {
    assert!(!awaited_is_owned(
        "fn consume(f : Future<Node>) : i32 {
    var n : Node = await f;
    return n.v;
}
fn main() : i32 { return consume(spawn fresh(3)) - 3; }
",
        "consume",
    ));
}

/// A local written from a proven launch and then from a parameter holds a
/// handle nothing proves on one path, so neither path is trusted.
#[test]
fn test_awaited_values_local_rewritten_from_a_parameter_is_not_owned() {
    assert!(!awaited_is_owned(
        "fn consume(g : Future<Node>, pick : bool) : i32 {
    var f : Future<Node> = spawn fresh(3);
    if (pick) { f = g; }
    var n : Node = await f;
    return n.v;
}
fn main() : i32 { return consume(spawn fresh(3), false) - 3; }
",
        "consume",
    ));
}

/// A handle copied from local to local is what its first local held: proven
/// behind a fresh launch, unproven behind a parameter.
#[test]
fn test_awaited_values_copied_handle_follows_the_local_it_came_from() {
    let consumer = |first: &str| {
        format!(
            "fn consume(g : Future<Node>) : i32 {{
    var a : Future<Node> = {first};
    var b : Future<Node> = a;
    var n : Node = await b;
    return n.v;
}}
fn main() : i32 {{ return consume(spawn fresh(3)) - 3; }}
"
        )
    };
    assert!(awaited_is_owned(&consumer("spawn fresh(3)"), "consume"));
    assert!(!awaited_is_owned(&consumer("g"), "consume"));
}

/// The result array of a join is minted by the join, so it is the awaiter's even
/// where its children are scalars nothing hands over, whichever local kept the
/// handle and with a deadline or without.
#[test]
fn test_awaited_values_join_kept_in_a_local_is_owned() {
    for wait in ["await j", "await k", "await k.timeout(1000)"] {
        let body = format!(
            "fn tick() : i32 {{ return 1; }}
fn consume() : i32 {{
    var j : Future<i32[]> = Future::all([ spawn tick(), spawn tick() ]);
    var k : Future<i32[]> = j;
    var got : i32[] = {wait};
    return got[0];
}}
fn main() : i32 {{ return consume() - 1; }}
"
        );
        assert!(awaited_is_owned(&body, "consume"), "{wait}");
    }
}

/// A local that held a join and then a parameter's handle may hold an array
/// somebody else releases.
#[test]
fn test_awaited_values_join_local_rewritten_from_a_parameter_is_not_owned() {
    assert!(!awaited_is_owned(
        "fn tick() : i32 { return 1; }
fn consume(g : Future<i32[]>, pick : bool) : i32 {
    var j : Future<i32[]> = Future::all([ spawn tick() ]);
    if (pick) { j = g; }
    var got : i32[] = await j;
    return got[0];
}
fn main() : i32 { return consume(Future::all([ spawn tick() ]), false) - 1; }
",
        "consume",
    ));
}

/// The predicate the frame and the caller must read the same way: which result
/// shapes may name an argument's storage.
#[test]
fn test_result_may_borrow_arguments_by_result_shape() {
    let class = || HirType::HeapOwned(Box::new(HirType::User(TypeId::new(3))));
    let shared = || HirType::HeapShared(Box::new(HirType::User(TypeId::new(3))));
    let future = |inner: HirType| HirType::Future(Box::new(inner));

    assert!(
        result_may_borrow_arguments(&future(class()), ResultOwner::Unproven),
        "an owned object the callee is not proven to hand over may name an argument"
    );
    assert!(
        !result_may_borrow_arguments(&future(class()), ResultOwner::Consumer),
        "a result proven fresh for its consumer names no argument"
    );
    assert!(
        !result_may_borrow_arguments(&future(HirType::I32), ResultOwner::Unproven),
        "a scalar result is its bits"
    );
    assert!(
        !result_may_borrow_arguments(&future(shared()), ResultOwner::Unproven),
        "a strong reference carries a count of its own"
    );
    assert!(
        result_may_borrow_arguments(&class(), ResultOwner::Unproven),
        "a plain non-`Future` result reads the same way"
    );
}
