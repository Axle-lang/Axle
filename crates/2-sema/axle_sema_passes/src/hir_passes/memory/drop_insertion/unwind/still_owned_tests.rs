//! What the edge of a raising call releases when a name leaves in its statement, off
//! real front-end output.

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::cfg::unwind;

use crate::tests;

const DECLARATIONS: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { print(\"d\"); }
}
class Tagged {
    node : Node;
    pub tag : i32;
    Tagged(own node : Node, tag : i32) { self.node = node; self.tag = tag; }
}
struct Pack { pub node : Node; pub tag : i32; }
enum Slot { Full(Node, i32), Empty }
@inline(never)
fn made(v : i32) : Node { return new Node(v); }
@inline(never)
fn boom() : i32 !Exception { throw Exception(\"m\"); }
@inline(never)
fn take(own n : Node, k : i32) : i32 { return n.v + k; }
@inline(never)
fn late(k : i32, own n : Node) : i32 { return n.v + k; }
@inline(never)
fn give(own n : Node, k : i32) : Node { return n; }
";

/// What the edge of one call runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Edge {
    /// The objects it releases whatever ran before.
    released: usize,
    /// The objects it releases unless their drop flag is set.
    released_behind_a_flag: usize,
    flags_cleared: usize,
}

impl Edge {
    const NOTHING: Edge = Edge::releases(0);

    /// `n` objects released by names no flag guards.
    const fn releases(n: usize) -> Edge {
        Edge {
            released: n,
            released_behind_a_flag: 0,
            flags_cleared: 0,
        }
    }

    /// One object released behind the flag the edge clears first.
    const CLEARS_THEN_RELEASES: Edge = Edge {
        released: 0,
        released_behind_a_flag: 1,
        flags_cleared: 1,
    };

    /// One object its flag says has left: nothing runs.
    const FLAG_LEFT_SET: Edge = Edge {
        released: 0,
        released_behind_a_flag: 1,
        flags_cleared: 0,
    };
}

impl HirVisit for Edge {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::If(guard) = &stmt.kind {
            self.released_behind_a_flag += guard.then_block.stmts.len();
            return;
        }
        if matches!(stmt.kind, HirStmtKind::DropOwnedObject { .. }) {
            self.released += 1;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(store) = &expr.kind {
            let clears = matches!(store.value.kind, HirExprKind::BoolLiteral(false))
                && matches!(store.target, HirLValue::Local(_));
            self.flags_cleared += usize::from(clears);
        }
        walk_hir_expr(self, expr);
    }
}

/// The edges of the calls to one function, in the order they are written.
struct EdgesOf<'p> {
    program: &'p HirProgram,
    callee: &'static str,
    edges: Vec<Edge>,
}

impl EdgesOf<'_> {
    fn is_the_callee(&self, target: &HirCallTarget) -> bool {
        let HirCallTarget::Function(id) = target else {
            return false;
        };
        self.program.functions[id.index()].name == self.callee
    }
}

impl HirVisit for EdgesOf<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if self.is_the_callee(&call.target) {
                let mut edge = Edge::default();
                for stmt in unwind::node_unwind_cleanups(expr).unwrap_or_default() {
                    edge.visit_stmt(stmt);
                }
                self.edges.push(edge);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The edges of the calls to `callee` in a function running `body`.
fn edges_of(callee: &'static str, body: &str) -> Vec<Edge> {
    edges_in(
        callee,
        &format!("fn job(c : bool) : i32 !Exception {{ {body} }}"),
    )
}

/// The edges of the calls to `callee` in the function `job` declares.
fn edges_in(callee: &'static str, job: &str) -> Vec<Edge> {
    edges_within("job", callee, job)
}

/// The edges of the calls to `callee` in the constructor of `Derived`, running `body`.
fn edges_of_constructor(callee: &'static str, body: &str) -> Vec<Edge> {
    let derived =
        format!("class Derived extends Tagged {{ Derived(c : bool) ! Exception {{ {body} }} }}");
    edges_within("Derived::__ctor", callee, &derived)
}

/// The edges of the calls to `callee` in `function`, which `source` declares.
fn edges_within(function: &str, callee: &'static str, source: &str) -> Vec<Edge> {
    let program = tests::analyze_code_uninlined(&format!(
        "{DECLARATIONS}{source}\nfn main() : i32 {{ return 0; }}"
    ));
    let mut found = EdgesOf {
        program: &program,
        callee,
        edges: Vec::new(),
    };
    found.visit_block(&tests::user_fn(&program, function).body);
    found.edges
}

#[test]
fn test_still_owned_an_operand_that_raises_releases_the_name_beside_it() {
    let bodies = [
        "let n = made(1); let k = new Tagged(own n, boom()); return k.tag;",
        "let n = made(1); let e = Slot::Full(n, boom()); return 1;",
        "let n = made(1); let p = Pack { node: n, tag: boom() }; return p.tag;",
        "let n = made(1); let t = (n, boom()); return t.1;",
        "let n = made(1); return take(own n, boom());",
        "let n = made(1); return late(boom(), own n);",
        "let n = made(1); late(boom(), own n); return 1;",
        "let n = made(1); return take(own n, 1 + boom() * 2);",
        "let n = made(1); return take(own n, c ? boom() : 3);",
    ];
    for body in bodies {
        assert_eq!(edges_of("boom", body), [Edge::releases(1)], "{body}");
    }
}

/// `super(…)` is a statement, and takes its arguments like the `new` of its base.
#[test]
fn test_still_owned_an_argument_of_super_waits_for_the_ones_beside_it() {
    let bodies = [
        "let n = made(1); super(own n, boom());",
        "super(made(1), boom());",
        "let n = made(1); super(own n, 1 + boom());",
        "let n = made(1); super(own n, c ? boom() : 3);",
    ];
    for body in bodies {
        let edges = edges_of_constructor("boom", body);
        assert_eq!(edges, [Edge::releases(1)], "{body}");
    }
    let made_after = "let k = boom(); super(made(1), k);";
    assert_eq!(edges_of_constructor("boom", made_after), [Edge::NOTHING]);
}

/// An array literal holds its elements once they are all there. The statement marks each
/// as given before the first runs, so the edge clears the mark of the ones that wait. An
/// element written after the last raise needs no edge.
#[test]
fn test_still_owned_the_elements_of_an_array_wait_for_the_ones_beside_them() {
    let elements = [
        ("[made(1), new Node(boom())]", 1),
        ("[made(1), made(2), new Node(boom())]", 2),
        ("[made(1), new Node(boom()), made(2)]", 1),
        ("[new Node(1), new Node(c ? boom() : 3)]", 1),
    ];
    for (literal, waiting) in elements {
        let body = format!("let a = {literal}; return a[0].v;");
        let released = Edge {
            released: 0,
            released_behind_a_flag: waiting,
            flags_cleared: waiting,
        };
        assert_eq!(edges_of("boom", &body), [released], "{body}");
    }
    let made_after = "let a = [new Node(boom()), made(1)]; return a[0].v;";
    assert_eq!(edges_of("boom", made_after), [Edge::NOTHING]);
}

/// The node that takes the name raises after it took it: the callee's to release.
#[test]
fn test_still_owned_the_taker_itself_releases_nothing() {
    let bodies = [
        "let n = made(1); return take(own n, boom());",
        "let n = made(1); take(own n, boom()); return 1;",
    ];
    for body in bodies {
        assert_eq!(edges_of("take", body), [Edge::NOTHING], "{body}");
    }
    let on_one_path = "let n = made(1); if (c) { return take(own n, boom()); } return 2;";
    assert_eq!(edges_of("take", on_one_path), [Edge::FLAG_LEFT_SET]);
}

/// What runs ahead of the taker in the same statement counts too, and what runs once
/// the name is taken does not.
#[test]
fn test_still_owned_follows_the_order_of_evaluation() {
    let ahead = "let n = made(1); return boom() + take(own n, 2);";
    assert_eq!(edges_of("boom", ahead), [Edge::releases(1)]);

    let after = "let n = made(1); return take(own n, 2) + boom();";
    assert_eq!(edges_of("boom", after), [Edge::NOTHING]);

    let given_first = "let n = made(1); return take(give(own n, 1), 2 + boom());";
    let edges = edges_of("boom", given_first);
    let revives = |edge: &Edge| edge.flags_cleared > 0;
    assert!(!edges.iter().any(revives), "`n` is gone when `boom` runs");
}

#[test]
fn test_still_owned_each_site_answers_for_what_has_not_left_yet() {
    let body = "let n = made(1); let m = made(2);
return take(own n, boom()) + take(own m, boom());";
    assert_eq!(
        edges_of("boom", body),
        [Edge::releases(2), Edge::releases(1)]
    );
}

/// The statement set the flag before its first operand ran, so the edge clears it.
#[test]
fn test_still_owned_a_flag_set_too_early_is_cleared_on_the_edge() {
    let bodies = [
        "let n = made(1); if (c) { return take(own n, boom()); } return 2;",
        "let n = made(1); if (c) { let k = new Tagged(own n, boom()); return k.tag; } return 2;",
        "let n = made(1); if (c) { late(boom(), own n); } return 2;",
        "let n = made(1); if (c) { return boom() + take(own n, 1); } return 2;",
        "let n = made(1); let k = new Tagged(c ? n : made(3), boom()); return k.tag;",
    ];
    for body in bodies {
        assert_eq!(
            edges_of("boom", body),
            [Edge::CLEARS_THEN_RELEASES],
            "{body}"
        );
    }
}

/// The handler resumes inside the statement, which takes the name after all: a release
/// on the edge would be the first of two.
#[test]
fn test_still_owned_a_handler_inside_the_statement_changes_nothing() {
    let bodies = [
        "let n = made(1); return take(own n, boom() catch _ { 8; });",
        "let n = made(1); let k = new Tagged(own n, boom() catch _ { 8; }); return k.tag;",
        "let n = made(1); if (c) { return take(own n, boom() catch _ { 8; }); } return 2;",
        "let n = made(1); if (c) { take(own n, boom() catch _ { 8; }); } return 2;",
    ];
    for body in bodies {
        assert_eq!(edges_of("boom", body), [Edge::NOTHING], "{body}");
    }
}

/// A name of the frame the statement does not take is released as it always was.
#[test]
fn test_still_owned_leaves_the_other_names_alone() {
    let body = "let x = made(5); let k = late(boom(), made(1)); return x.v + k;";
    assert_eq!(edges_of("boom", body), [Edge::releases(1)]);
}

/// An `own` parameter is the frame's until it leaves, as a fresh object is.
#[test]
fn test_still_owned_an_own_parameter_is_released_by_a_raise_before_it_leaves() {
    let jobs = [
        "fn job(own n : Node) : i32 !Exception { let k = boom(); return take(own n, k); }",
        "fn job(own n : Node) : i32 !Exception { return take(own n, boom()); }",
        "fn job(own n : Node) : Node !Exception { let k = boom(); return n; }",
        "fn job(own n : Node) : Tagged !Exception { let k = boom(); return new Tagged(own n, k); }",
    ];
    for job in jobs {
        assert_eq!(edges_in("boom", job), [Edge::releases(1)], "{job}");
    }
}

#[test]
fn test_still_owned_an_own_parameter_that_left_is_released_by_no_raise() {
    let left =
        "fn job(own n : Node) : i32 !Exception { let k = take(own n, 1); return k + boom(); }";
    assert_eq!(edges_in("boom", left), [Edge::NOTHING]);
    assert_eq!(edges_in("take", left), [Edge::NOTHING]);
}
