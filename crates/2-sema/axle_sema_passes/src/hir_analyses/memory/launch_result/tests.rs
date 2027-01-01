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
    Node(v : i32) { self.v = v; }
}
class Holder {
    pub(file) n : Node;
    Holder(own n : Node) { self.n = n; }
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

/// Whether the awaiter releases the `Node` that `awaited` resolves to, when `declared` holds
/// the functions that launch it.
///
/// Read off the release itself: the proof is made before the arrays get theirs, which are
/// more uses of an array than the proof admits.
fn resolves_to_an_owned_node(declared: &str, awaited: &str) -> bool {
    let program = tests::analyze_code_uninlined(&format!(
        "{PRELUDE}fn part(h : Shared<Holder>) : Node {{ return h.n; }}
fn started() : Future<Node> {{ return spawn fresh(3); }}
fn lent(h : Shared<Holder>) : Future<Node> {{ return spawn part(h); }}
{declared}
fn consume(h : Shared<Holder>, k : i32) : i32 {{
    let n = await {awaited};
    return n.v;
}}
fn main() : i32 {{ return consume(share new Holder(new Node(3)), 0) - 3; }}
"
    ));
    let releases = tests::count_stmts(&program, "consume", |kind| {
        matches!(kind, HirStmtKind::DropOwnedObject { .. })
    });
    releases == 1
}

/// A function that returns a task it launched hands its caller the value the task resolves
/// to, however the handle reaches the `return`.
#[test]
fn test_awaited_values_task_launched_by_a_callee_is_owned() {
    let launchers = [
        "return spawn fresh(k);",
        "let f = spawn fresh(k); return f;",
        "let f = spawn fresh(k); let g = f; return g;",
        "var f = spawn fresh(1); if (k > 0) { f = spawn fresh(2); } return f;",
        "if (k > 0) { return spawn fresh(k); } return started();",
        "return k > 0 ? started() : spawn fresh(k);",
        "return match (k) { 0 => started(), _ => spawn fresh(k) };",
    ];
    for body in launchers {
        let declared = format!("fn start(k : i32) : Future<Node> {{ {body} }}");
        assert!(
            resolves_to_an_owned_node(&declared, "start(k)"),
            "`{body}` returns only tasks it launched"
        );
    }
}

/// `null` names no task, so a variable that starts empty, or is emptied after its await,
/// is judged by the tasks it was given.
#[test]
fn test_awaited_values_a_nullable_handle_is_judged_by_its_launches() {
    let stored = |task: &str| {
        format!(
            "fn consume(h : Shared<Holder>, k : i32) : i32 {{
    var f : Future<Node> | null = null;
    if (k > 0) {{ f = {task}; }}
    if (f == null) {{ return 0; }}
    let n = await f;
    f = null;
    return n.v;
}}
fn part(h : Shared<Holder>) : Node {{ return h.n; }}
fn main() : i32 {{ return consume(share new Holder(new Node(3)), 1) - 3; }}
"
        )
    };
    assert!(awaited_is_owned(&stored("spawn fresh(3)"), "consume"));
    assert!(!awaited_is_owned(&stored("spawn part(h)"), "consume"));
}

/// One path that returns a task whose value somebody else owns, or a handle that was given
/// to the function, is enough: the awaiter releasing it would be the second release.
#[test]
fn test_awaited_values_task_of_a_callee_that_may_resolve_to_a_borrow_is_not_owned() {
    let launchers = [
        "return lent(h);",
        "let f = lent(h); return f;",
        "var f = spawn fresh(1); if (k > 0) { f = lent(h); } return f;",
        "if (k > 0) { return lent(h); } return spawn fresh(k);",
        "return k > 0 ? lent(h) : spawn fresh(k);",
        "return match (k) { 0 => lent(h), _ => spawn fresh(k) };",
        "return given(lent(h));",
    ];
    for body in launchers {
        let declared = format!(
            "fn given(f : Future<Node>) : Future<Node> {{ return f; }}
fn start(h : Shared<Holder>, k : i32) : Future<Node> {{ {body} }}"
        );
        assert!(
            !resolves_to_an_owned_node(&declared, "start(h, k)"),
            "`{body}` may return the task of a borrowed value"
        );
    }
}

/// An array of tasks is judged by every handle put in it, through each function that
/// returns it.
#[test]
fn test_awaited_values_array_of_tasks_made_by_a_callee() {
    let filled = |second: &str| {
        format!(
            "fn many(h : Shared<Holder>) : Future<Node>[] {{
    let fs = new Future<Node>[2];
    fs[0] = spawn fresh(1);
    fs[1] = {second};
    return fs;
}}
fn relayed(h : Shared<Holder>) : Future<Node>[] {{ return many(h); }}"
        )
    };
    for awaited in ["many(h)[k]", "relayed(h)[k]"] {
        assert!(
            resolves_to_an_owned_node(&filled("started()"), awaited),
            "every slot of `{awaited}` was launched for the caller"
        );
        assert!(
            !resolves_to_an_owned_node(&filled("lent(h)"), awaited),
            "one slot of `{awaited}` resolves to a part of `h`"
        );
    }
}

/// Copying an array of tasks copies its handles: the copy is judged by what it was copied from.
#[test]
fn test_awaited_values_copied_array_of_tasks_follows_its_source() {
    let copied = |task: &str| {
        format!(
            "fn many(h : Shared<Holder>) : Future<Node>[] {{ return [{task}]; }}
fn copy(h : Shared<Holder>) : Future<Node>[] {{ let fs = many(h); return [...fs]; }}
fn joined(h : Shared<Holder>) : Future<Node>[] {{ return [...many(h), ...many(h)]; }}"
        )
    };
    for awaited in ["copy(h)[k]", "joined(h)[k]"] {
        assert!(resolves_to_an_owned_node(&copied("started()"), awaited));
        assert!(!resolves_to_an_owned_node(&copied("lent(h)"), awaited));
    }
}

/// An array the callee hands to somebody else may come back with other tasks in it.
#[test]
fn test_awaited_values_array_of_tasks_a_callee_lets_others_fill_is_not_owned() {
    let declared = "fn fill(mut fs : Future<Node>[], h : Shared<Holder>) { fs[0] = lent(h); }
fn many(h : Shared<Holder>) : Future<Node>[] {
    var fs = new Future<Node>[1];
    fs[0] = spawn fresh(1);
    fill(mut fs, h);
    return fs;
}";
    assert!(!resolves_to_an_owned_node(declared, "many(h)[k]"));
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

/// A handle rebound to another fresh launch still resolves to an object its awaiter owns.
#[test]
fn test_awaited_values_fresh_launch_rebound_to_another_fresh_launch_is_owned() {
    assert!(awaited_is_owned(
        "fn consume() : i32 {
    var f : Future<Node> = spawn fresh(3);
    f = spawn fresh(4);
    var n : Node = await f;
    return n.v - 4;
}
fn main() : i32 { return consume() - 0; }
",
        "consume",
    ));
}
