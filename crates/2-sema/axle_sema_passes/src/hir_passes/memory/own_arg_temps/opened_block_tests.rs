//! Which inline `catch` has its block opened, and where its statements land.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use crate::tests::{analyze_code_uninlined, user_fn};

/// Each maker loops, so no inliner turns the call into the allocation behind it.
const MAKERS: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }
struct Spot { x : i32; }
class Held {
    pub item : Node;
    Held() { self.item = new Node(1); }
    pub fn view(self) : Node { return self.item; }
    pub fn spot(self) : Spot { return Spot { x: turns(self.item.v) }; }
}
fn turns(n : i32) : i32 { var k = 0; while (k < n) { k = k + 1; } return k; }
fn made(n : i32) : Node !Exception { if (n > 9) { throw Exception(\"m\"); } return new Node(turns(n)); }
fn counted(n : i32) : i32 !Exception { if (n > 9) { throw Exception(\"m\"); } return turns(n); }
fn both(a : Node, b : Node) : i32 { return a.v + b.v; }
fn beside(a : Spot, b : Node) : i32 { return a.x + b.v; }
fn read(a : Node) : i32 { return a.v; }
";

/// How many `catch` blocks of `job` with `body` still give a value to an expression.
fn closed_blocks(body: &str) -> usize {
    struct Closed {
        blocks: usize,
    }
    impl HirVisit for Closed {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Block(block) = &expr.kind {
                let tries = |stmt: &HirStmt| matches!(stmt.kind, HirStmtKind::TryCatch(_));
                let gives_a_value = block.result.is_some();
                self.blocks += usize::from(gives_a_value && block.stmts.iter().any(tries));
            }
            walk_hir_expr(self, expr);
        }
    }

    let source = format!("{MAKERS}fn job(held : Held, n : i32) : i32 {{ {body} }}");
    let program = analyze_code_uninlined(&source);
    let mut closed = Closed { blocks: 0 };
    walk_hir_function(&mut closed, user_fn(&program, "job"));
    closed.blocks
}

/// How many stores of `job` with `body` go to a local named `name`.
fn stores_into(body: &str, name: &str) -> usize {
    struct Stores {
        targets: Vec<LocalId>,
    }
    impl HirVisit for Stores {
        fn visit_expr(&mut self, expr: &HirExpr) {
            self.targets
                .extend(expr.stored_into_local().map(|(target, _)| target));
            walk_hir_expr(self, expr);
        }
    }

    let source = format!("{MAKERS}fn job(held : Held, n : i32) : i32 {{ {body} }}");
    let program = analyze_code_uninlined(&source);
    let job = user_fn(&program, "job");
    let mut stores = Stores {
        targets: Vec::new(),
    };
    walk_hir_function(&mut stores, job);

    let is_named = |target: &&LocalId| {
        job.locals
            .iter()
            .any(|local| local.id == **target && local.name == name)
    };
    stores.targets.iter().filter(is_named).count()
}

/// How many objects of `job` with `body` the frame or the arena reclaims by itself.
fn objects_off_the_heap(body: &str) -> usize {
    struct OffTheHeap {
        objects: usize,
    }
    impl HirVisit for OffTheHeap {
        fn visit_expr(&mut self, expr: &HirExpr) {
            self.objects += usize::from(matches!(
                expr.kind,
                HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_)
            ));
            walk_hir_expr(self, expr);
        }
    }

    let source = format!("{MAKERS}fn job(held : Held, n : i32) : i32 {{ {body} }}");
    let program = analyze_code_uninlined(&source);
    let mut off = OffTheHeap { objects: 0 };
    walk_hir_function(&mut off, user_fn(&program, "job"));
    off.objects
}

#[test]
fn test_opened_block_a_caught_object_stands_ahead_of_its_statement() {
    let bodies = [
        "let node = made(n) catch _ { new Node(3); }; return node.v;",
        "var node = new Node(1); node = made(n) catch _ { new Node(3); }; return node.v;",
        "return (made(n) catch _ { new Node(3); }).v;",
        "made(n) catch _ { new Node(3); }; return n;",
        "let node = made(n) catch _ { return 5; }; return node.v;",
    ];
    for body in bodies {
        assert_eq!(closed_blocks(body), 0, "{body}");
    }
}

/// A name that receives the value is filled itself: no second name is left beside it.
#[test]
fn test_opened_block_fills_the_name_that_receives_it() {
    let received = [
        "let node = made(n) catch _ { new Node(3); }; return node.v;",
        "var node = new Node(1); node = made(n) catch _ { new Node(3); }; return node.v;",
    ];
    for body in received {
        assert_eq!(stores_into(body, "__catch_tmp"), 0, "{body}");
        assert_eq!(stores_into(body, "node"), 2, "{body}");
    }
    let read_once = "return (made(n) catch _ { new Node(3); }).v;";
    assert_eq!(stores_into(read_once, "__catch_tmp"), 0);
}

/// The name is wider than what the block fills: the block's own name stays.
#[test]
fn test_opened_block_keeps_its_name_under_a_widening() {
    let wider = "let node : Node | null = made(n) catch _ { new Node(3); }; return node?.v ?? 0;";
    assert_eq!(closed_blocks(wider), 0);
    assert_eq!(stores_into(wider, "__catch_tmp"), 2);
}

/// A handler may hold a `catch` of its own: both are opened.
#[test]
fn test_opened_block_reaches_a_catch_inside_a_handler() {
    let nested =
        "let node = made(n) catch _ { made(n - 9) catch _ { new Node(3); }; }; return node.v;";
    assert_eq!(closed_blocks(nested), 0);
}

/// A number has no owner to look for.
#[test]
fn test_opened_block_leaves_a_caught_number_where_it_is() {
    assert_eq!(
        closed_blocks("let count = counted(n) catch _ { 3; }; return count;"),
        1
    );
}

/// `held.spot()` runs first and is not copied into a name.
#[test]
fn test_opened_block_stays_behind_an_operand_that_keeps_its_place() {
    let behind = "return beside(held.spot(), made(n) catch _ { new Node(3); });";
    assert_eq!(closed_blocks(behind), 1);
}

/// `held.view()` is named ahead, since the block may release what it looks at: the block
/// follows it.
#[test]
fn test_opened_block_follows_a_look_that_is_named() {
    let behind = "return both(held.view(), made(n) catch _ { new Node(3); });";
    assert_eq!(closed_blocks(behind), 0);
}

/// How many values `job` with `body` still takes out of a `match` or a `?:`.
fn choices_taken_whole(body: &str) -> usize {
    struct Whole {
        choices: usize,
    }
    impl HirVisit for Whole {
        fn visit_expr(&mut self, expr: &HirExpr) {
            let gives_a_value = expr.ty != HirType::Unit;
            self.choices += usize::from(gives_a_value && expr.arms_that_end_apart().is_some());
            walk_hir_expr(self, expr);
        }
    }

    let source = format!("{MAKERS}fn job(held : Held, n : i32) : i32 {{ {body} }}");
    let program = analyze_code_uninlined(&source);
    let mut whole = Whole { choices: 0 };
    walk_hir_function(&mut whole, user_fn(&program, "job"));
    whole.choices
}

/// An arm that builds its object over several statements stores it like any other.
#[test]
fn test_opened_block_an_arm_of_several_statements_ends_with_a_store() {
    let bodies = [
        "let node = match n { 1 => new Node(1), _ => { let a = new Node(2); a; }, }; return node.v;",
        "let node = match n { 1 => new Node(1), _ => { turns(n); new Node(2); }, }; return node.v;",
        "let node = match n { 1 => { let c = new Node(1); c; }, _ => { let a = new Node(2); let b = a; b; }, }; return node.v;",
        "return read(match n { 1 => new Node(1), _ => { let a = new Node(2); a; }, });",
        "let row = match n { 1 => new i32[1], _ => { turns(n); new i32[2]; }, }; return row[0];",
    ];
    for body in bodies {
        assert_eq!(choices_taken_whole(body), 0, "{body}");
    }
}

/// What an arm gives in place needs no statement, and a payload stays the enum's.
#[test]
fn test_opened_block_leaves_whole_a_choice_with_nothing_to_open() {
    let bodies = [
        "let node = match n { 1 => new Node(1), _ => new Node(2), }; return node.v;",
        "let count = match n { 1 => 1, _ => { let k = turns(n); k; }, }; return count;",
        "let row = match n { 1 => [1, 2], _ => [3, 4], }; return row[0];",
        "let a = new Node(1); let node = match n { 1 => { turns(n); a; }, _ => new Node(2), }; return node.v;",
    ];
    for body in bodies {
        assert_eq!(choices_taken_whole(body), 1, "{body}");
    }
}

/// The name an argument is given is filled arm by arm, as the name of a `let` is.
#[test]
fn test_opened_block_in_an_arm_of_an_argument_fills_the_name_of_the_argument() {
    let caught = "(made(n) catch _ { new Node(3); })";
    let bodies = [
        format!("return read(n > 3 ? {caught} : new Node(1));"),
        format!("return read(n > 3 ? new Node(1) : {caught});"),
        format!("return read(n > 3 ? held.view() : {caught});"),
        format!("return read(n > 3 ? {caught} : {caught}) + read({caught});"),
        format!("if (read(n > 3 ? {caught} : new Node(1)) > 2) {{ return 1; }} return 2;"),
    ];
    for body in bodies {
        assert_eq!(closed_blocks(&body), 0, "{body}");
        assert_eq!(stores_into(&body, "__catch_tmp"), 0, "{body}");
    }
}

/// The choice is opened around the block, and every arm fills the name.
#[test]
fn test_opened_block_in_an_arm_fills_the_name_the_choice_goes_to() {
    let caught = "(made(n) catch _ { new Node(3); })";
    let bodies = [
        (
            format!("let node = n > 3 ? {caught} : new Node(1); return node.v;"),
            3,
        ),
        (
            format!("let node = n > 3 ? new Node(1) : {caught}; return node.v;"),
            3,
        ),
        (
            format!("let node = n > 3 ? {caught} : {caught}; return node.v;"),
            4,
        ),
        (
            format!(
                "let node = n > 3 ? (n > 5 ? {caught} : new Node(2)) : new Node(1); return node.v;"
            ),
            4,
        ),
        (
            format!("let node = match n {{ 1 => new Node(1), _ => {caught}, }}; return node.v;"),
            3,
        ),
        (
            format!(
                "var node = new Node(8); node = n > 3 ? {caught} : new Node(1); return node.v;"
            ),
            3,
        ),
        (
            "let node = n > 3 ? (made(n) catch _ { return 5; }) : new Node(1); return node.v;"
                .to_string(),
            2,
        ),
    ];
    for (body, stores) in bodies {
        assert_eq!(closed_blocks(&body), 0, "{body}");
        assert_eq!(stores_into(&body, "node"), stores, "{body}");
        assert_eq!(stores_into(&body, "__catch_tmp"), 0, "{body}");
    }
}

/// A choice without such a block is one value, and stays one.
#[test]
fn test_opened_block_leaves_a_plain_choice_whole() {
    let plain = "let node = n > 3 ? new Node(2) : new Node(1); return node.v;";
    assert_eq!(stores_into(plain, "node"), 0);
}

/// A number the arm yields has no name to fill.
#[test]
fn test_opened_block_stays_in_the_arm_that_runs_it() {
    let arm = "return n > 0 ? (made(n) catch _ { new Node(3); }).v : 0;";
    assert_eq!(closed_blocks(arm), 1);
}

/// The name frees what it holds as an object of the heap. One left in the arena would
/// run its destructor again at the rewind, over memory that name gave back.
#[test]
fn test_opened_block_builds_on_the_heap_what_its_name_releases() {
    let caught = "(made(n) catch _ { new Node(3); })";
    let bodies = [
        format!("let node = {caught}; return node.v;"),
        format!("var node = new Node(1); node = {caught}; return node.v;"),
        format!("var node : Node; node = {caught}; return node.v;"),
        format!("return {caught}.v;"),
        format!("{caught}; return n;"),
        format!("var s = 0; for i of 0..n {{ let node = {caught}; s = s + node.v; }} return s;"),
        format!("let node = {caught}; let other = {caught}; return node.v + other.v;"),
        format!("let node = n > 3 ? {caught} : new Node(1); return node.v;"),
        format!("let node = match n {{ 1 => new Node(1), _ => {caught}, }}; return node.v;"),
        format!("return both(held.view(), {caught});"),
        "let node = match n { 1 => new Node(1), _ => { let a = new Node(2); let b = a; b; }, }; return node.v;".to_string(),
        format!("let node : Node | null = {caught}; return node?.v ?? 0;"),
        "let node = made(n) catch _ { n > 3 ? new Node(3) : new Node(4); }; return node.v;"
            .to_string(),
        "let node = made(n) catch _ { made(n - 9) catch _ { new Node(3); }; }; return node.v;"
            .to_string(),
    ];
    for body in bodies {
        assert_eq!(objects_off_the_heap(&body), 0, "{body}");
    }
}

/// Nothing a block fills is involved: the frame keeps its object.
#[test]
fn test_opened_block_leaves_an_object_of_the_frame_in_the_frame() {
    assert_eq!(
        objects_off_the_heap("let node = new Node(n); return node.v;"),
        1
    );
}
