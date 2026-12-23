//! Every loop that waits becomes a `while (true)` whose test and step are
//! statements, the one loop shape `segments` cuts.
//!
//! ```text
//! while (c) { b }          while (true) { if (!c) { break; } b }
//!
//! for (i; c; u) { b }      i;
//!                          let __lp = false;
//!                          while (true) {
//!                            if (__lp) { u; }
//!                            __lp = true;
//!                            if (!c) { break; }
//!                            b
//!                          }
//!
//! do { b } while (c)       let __lp = false;
//!                          while (true) {
//!                            if (__lp) { if (!c) { break; } }
//!                            __lp = true;
//!                            b
//!                          }
//! ```
//!
//! A `for (i of lo..hi)` is the same loop around a counter of its own
//! ([`for_of`]).
//!
//! What runs between two turns sits at the head of the next one, so `continue`
//! means "back to the header" in all of them, and a wait in a test or a step is an
//! ordinary statement by the time `normalize` hoists it.
//!
//! Entry: the body before its awaits are hoisted, its cleanups already written
//! as statements. Exit: no loop around an `await` but `while (true)`. A loop that
//! does not wait is left as it was written.

mod for_of;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming::machine_loop_turned_name;
use axle_hir_core::ops::UnaryOp;
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue, HirUnaryExpr};
use axle_hir::program::{HirFunction, HirLocal, NodeIdAllocator};
use axle_hir::stmt::{
    HirBlock, HirDoWhileStmt, HirForLoopStmt, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl,
    HirWhileStmt,
};
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};

use crate::hir_passes::concurrency::machine_lowering::extract::stmt_contains_await;
use crate::hir_passes::concurrency::machine_lowering::synth;
use crate::hir_passes::LocalMinter;

/// Give every waiting loop of `f` the shape `segments` cuts.
pub(super) fn run(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
    let mut loops = WaitingLoops {
        ids,
        minter: LocalMinter::for_function(f),
        counters: Vec::new(),
    };
    loops.rewrite_block(&mut f.body);
    let counters = loops.counters;
    loops.minter.commit_to(f);
    adopt(counters, f);
}

/// Give `f` the counters it does not list: a source `for … of` names its counter
/// in its pattern alone, and the frame has a field per local listed.
fn adopt(counters: Vec<HirLocal>, f: &mut HirFunction) {
    for counter in counters {
        if f.locals.iter().all(|local| local.id != counter.id) {
            f.locals.push(counter);
        }
    }
}

struct WaitingLoops<'a> {
    ids: &'a mut NodeIdAllocator,
    minter: LocalMinter,
    /// The counters of the `for … of` loops rewritten.
    counters: Vec<HirLocal>,
}

impl NodeBuilder for WaitingLoops<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirStmtRewrite for WaitingLoops<'_> {
    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if !stmt_contains_await(&stmt) {
            out.push(stmt);
            return;
        }
        let span = synth(stmt.span);
        match stmt.kind {
            HirStmtKind::While(w) => self.rewrite_while(w, span, out),
            HirStmtKind::DoWhile(w) => self.rewrite_do_while(w, span, out),
            HirStmtKind::ForLoop(l) => self.rewrite_for(l, span, out),
            HirStmtKind::ForOf(l) => self.rewrite_for_of(l, span, out),
            kind => walk_stmt_rewrite(self, HirStmt::new(kind, stmt.span), out),
        }
    }
}

impl WaitingLoops<'_> {
    fn rewrite_while(&mut self, w: HirWhileStmt, span: Span, out: &mut Vec<HirStmt>) {
        let test = self.exit_unless(w.condition);
        self.endless(test, w.body, span, out);
    }

    fn rewrite_do_while(&mut self, w: HirDoWhileStmt, span: Span, out: &mut Vec<HirStmt>) {
        let test = self.exit_unless(w.condition);
        let head = self.after_the_first_turn(test, span, out);
        self.endless(head, w.body, span, out);
    }

    fn rewrite_for(&mut self, l: HirForLoopStmt, span: Span, out: &mut Vec<HirStmt>) {
        if let Some(init) = l.init {
            out.push(*init);
        }
        let mut head = Vec::new();
        if let Some(update) = l.update {
            let step = HirStmt::new(HirStmtKind::Expression(update), span);
            head = self.after_the_first_turn(vec![step], span, out);
        }
        if let Some(test) = l.condition {
            head.extend(self.exit_unless(test));
        }
        self.endless(head, l.body, span, out);
    }

    /// `while (true) { head; body }`, the loops inside `body` rewritten too.
    fn endless(
        &mut self,
        mut head: Vec<HirStmt>,
        mut body: HirBlock,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        self.rewrite_block(&mut body);
        head.append(&mut body.stmts);
        body.stmts = head;
        let always = self.boolean(true, span);
        out.push(HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: always,
                body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            span,
        ));
    }

    /// `if (!test) { break; }`, or nothing for a test that is `true` as written.
    fn exit_unless(&mut self, test: HirExpr) -> Vec<HirStmt> {
        if matches!(test.kind, HirExprKind::BoolLiteral(true)) {
            return Vec::new();
        }
        let span = synth(test.span);
        let failed = self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::LogicalNot,
                operand: Box::new(test),
            }),
        );
        let leave = HirStmt::new(HirStmtKind::Break, span);
        vec![only_if(failed, vec![leave], span)]
    }

    /// `if (__lp) { stmts } __lp = true;`, with `let __lp = false;` pushed ahead
    /// of the loop: `stmts` run at the head of every turn but the first.
    fn after_the_first_turn(
        &mut self,
        stmts: Vec<HirStmt>,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> Vec<HirStmt> {
        let turned = self
            .minter
            .fresh(|id| machine_loop_turned_name(id.0), HirType::Bool, span);
        out.push(self.declare_false(turned, span));
        let has_turned = self.build_expr(span, HirType::Bool, HirExprKind::Local(turned));
        vec![
            only_if(has_turned, stmts, span),
            self.set_true(turned, span),
        ]
    }

    fn declare_false(&mut self, flag: LocalId, span: Span) -> HirStmt {
        let init = self.boolean(false, span);
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: flag,
                name: machine_loop_turned_name(flag.0),
                ty: HirType::Bool,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            span,
        )
    }

    fn set_true(&mut self, flag: LocalId, span: Span) -> HirStmt {
        let value = Box::new(self.boolean(true, span));
        let store = HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(flag),
            value,
        });
        HirStmt::new(
            HirStmtKind::Expression(self.build_expr(span, HirType::Unit, store)),
            span,
        )
    }

    fn boolean(&mut self, value: bool, span: Span) -> HirExpr {
        self.build_expr(span, HirType::Bool, HirExprKind::BoolLiteral(value))
    }
}

/// `if (condition) { stmts }`
fn only_if(condition: HirExpr, stmts: Vec<HirStmt>, span: Span) -> HirStmt {
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition,
            then_block: HirBlock::new(stmts, span),
            else_arm: None,
        }),
        span,
    )
}

#[cfg(test)]
#[allow(clippy::wildcard_enum_match_arm)]
mod tests {
    use std::collections::HashSet;

    use axle_hir_core::naming::FOR_INDEX_LOCAL;
    use axle_hir_core::verdict::MachineForm;

    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

    use super::*;
    use crate::tests::{analyze_code_uninlined, user_fn};

    const PRELUDE: &str = "fn tick(n : i32) : i32 { sleep(1); return n; }\n";

    /// `probe`, written as `body`, once its waiting loops are rewritten.
    fn rewritten(body: &str) -> HirFunction {
        let source = format!(
            "{PRELUDE}fn probe(n : i32) : i32 {{\n{body}\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        let hir = analyze_code_uninlined(&source);
        let mut probe = user_fn(&hir, "probe").clone();
        assert_eq!(
            probe.machine,
            MachineForm::Plain,
            "the source function is read, not its clone"
        );
        run(&mut probe, &mut NodeIdAllocator::new(u32::MAX / 2));
        probe
    }

    /// The loops of `probe`'s own statement list.
    fn loops(probe: &HirFunction) -> Vec<&HirWhileStmt> {
        probe.body.stmts.iter().filter_map(as_while).collect()
    }

    fn as_while(stmt: &HirStmt) -> Option<&HirWhileStmt> {
        match &stmt.kind {
            HirStmtKind::While(w) => Some(w),
            _ => None,
        }
    }

    fn is_endless(w: &HirWhileStmt) -> bool {
        matches!(w.condition.kind, HirExprKind::BoolLiteral(true))
    }

    /// The statements of the first loop's turn, named by their shape.
    fn turn_of(probe: &HirFunction) -> Vec<&'static str> {
        loops(probe)[0]
            .body
            .stmts
            .iter()
            .map(|stmt| match &stmt.kind {
                HirStmtKind::If(_) => "if",
                HirStmtKind::Expression(_) => "expr",
                _ => "other",
            })
            .collect()
    }

    fn flags(probe: &HirFunction) -> usize {
        probe
            .locals
            .iter()
            .filter(|local| local.name.starts_with("__lp_"))
            .count()
    }

    #[test]
    fn test_waiting_loops_while_tests_at_the_head_of_each_turn() {
        let probe = rewritten(
            "var i : i32 = 0;
            while (i < n) { i = i + await spawn tick(1); }
            return i;",
        );
        assert!(is_endless(loops(&probe)[0]));
        assert_eq!(turn_of(&probe), ["if", "expr"]);
        assert_eq!(flags(&probe), 0, "a `while` has nothing between two turns");
    }

    #[test]
    fn test_waiting_loops_while_true_gains_no_test() {
        let probe = rewritten(
            "var i : i32 = 0;
            while (true) { i = i + await spawn tick(1); if (i > n) { break; } }
            return i;",
        );
        assert_eq!(turn_of(&probe), ["expr", "if"]);
    }

    /// The step, the flag, the test, then the body.
    #[test]
    fn test_waiting_loops_for_steps_before_it_tests() {
        let probe = rewritten(
            "var s : i32 = 0;
            for (var i : i32 = 0; i < n; i = i + 1) { s = s + await spawn tick(i); }
            return s;",
        );
        assert!(is_endless(loops(&probe)[0]));
        assert_eq!(turn_of(&probe), ["if", "expr", "if", "expr"]);
        assert_eq!(flags(&probe), 1);
    }

    /// The test, the flag, then the body: the first turn is not tested.
    #[test]
    fn test_waiting_loops_do_while_tests_from_the_second_turn() {
        let probe = rewritten(
            "var i : i32 = 0;
            do { i = i + await spawn tick(1); } while (i < n);
            return i;",
        );
        assert!(is_endless(loops(&probe)[0]));
        assert_eq!(turn_of(&probe), ["if", "expr", "expr"]);
        assert_eq!(flags(&probe), 1);
    }

    #[test]
    fn test_waiting_loops_a_wait_in_the_test_alone_is_enough() {
        let probe = rewritten(
            "var i : i32 = 0;
            while (i < await spawn tick(n)) { i = i + 1; }
            return i;",
        );
        assert!(is_endless(loops(&probe)[0]));
    }

    #[test]
    fn test_waiting_loops_a_loop_that_does_not_wait_is_left_alone() {
        let probe = rewritten(
            "var i : i32 = 0;
            while (i < n) { i = i + 1; }
            return i + await spawn tick(1);",
        );
        assert!(!is_endless(loops(&probe)[0]));
        assert_eq!(flags(&probe), 0);
    }

    /// Both loops wait, so both are rewritten, the inner flag set back to false
    /// on every turn of the outer loop.
    #[test]
    fn test_waiting_loops_reaches_a_loop_inside_a_loop() {
        let probe = rewritten(
            "var s : i32 = 0;
            for (var i : i32 = 0; i < n; i = i + 1) {
                for (var j : i32 = 0; j < n; j = j + 1) { s = s + await spawn tick(j); }
            }
            return s;",
        );
        assert_eq!(flags(&probe), 2);
        let turn = &loops(&probe)[0].body;
        let inner: Vec<&HirWhileStmt> = turn.stmts.iter().filter_map(as_while).collect();
        assert_eq!(inner.len(), 1);
        assert!(is_endless(inner[0]));
    }

    /// The statements of a turn's first `if`: what runs between two turns.
    fn between_turns(probe: &HirFunction) -> &[HirStmt] {
        let HirStmtKind::If(step) = &loops(probe)[0].body.stmts[0].kind else {
            panic!("a turn of a counted loop starts with its step");
        };
        &step.then_block.stmts
    }

    /// Every counter `probe` declares, each checked to be a local it lists.
    fn counters(probe: &HirFunction) -> usize {
        let declared = probe
            .body
            .stmts
            .iter()
            .filter_map(HirStmt::as_variable_decl);
        declared
            .filter(|decl| decl.name == FOR_INDEX_LOCAL)
            .inspect(|decl| {
                let listed = probe.locals.iter().filter(|l| l.id == decl.local).count();
                assert_eq!(listed, 1, "the frame has one field per counter");
            })
            .count()
    }

    #[test]
    fn test_waiting_loops_for_of_counts_in_a_local() {
        let probe = rewritten(
            "var s : i32 = 0;
            for (i of 0..n) { s = s + await spawn tick(i); }
            return s;",
        );
        assert!(is_endless(loops(&probe)[0]));
        assert_eq!(turn_of(&probe), ["if", "expr", "if", "expr"]);
        assert_eq!(counters(&probe), 1);
        assert_eq!(between_turns(&probe).len(), 1, "the step alone");
    }

    /// `hi` may be its type's last value, so the loop leaves ahead of the step.
    #[test]
    fn test_waiting_loops_inclusive_for_of_leaves_before_it_steps() {
        let probe = rewritten(
            "var s : i32 = 0;
            for (i of 0..=n) { s = s + await spawn tick(i); }
            return s;",
        );
        let between = between_turns(&probe);
        assert_eq!(between.len(), 2);
        assert!(matches!(between[0].kind, HirStmtKind::If(_)));
    }

    /// An array's loop lists its counter already: it gets no second field.
    #[test]
    fn test_waiting_loops_for_of_an_array_keeps_its_one_counter() {
        let probe = rewritten(
            "let xs : i32[] = [1, 2, n];
            var s : i32 = 0;
            for (x of xs) { s = s + await spawn tick(x); }
            return s;",
        );
        let walks = probe.locals.iter().filter(|l| l.name == FOR_INDEX_LOCAL);
        assert_eq!(walks.count(), 1);
    }

    #[test]
    fn test_waiting_loops_a_for_of_that_does_not_wait_is_left_alone() {
        let probe = rewritten(
            "var s : i32 = 0;
            for (i of 0..n) { s = s + i; }
            return s + await spawn tick(1);",
        );
        assert!(loops(&probe).is_empty());
        assert_eq!(counters(&probe), 0);
    }

    /// Each reading of `hi` is a node of its own.
    #[test]
    fn test_waiting_loops_for_of_shares_no_node() {
        struct Ids(Vec<u32>);
        impl HirVisit for Ids {
            fn visit_expr(&mut self, expr: &HirExpr) {
                self.0.push(expr.id.0);
                walk_hir_expr(self, expr);
            }
        }
        let probe = rewritten(
            "var s : i32 = 0;
            for (i of 0..=n) { s = s + await spawn tick(i); }
            return s;",
        );
        let mut ids = Ids(Vec::new());
        walk_hir_block(&mut ids, &probe.body);
        let distinct: HashSet<u32> = ids.0.iter().copied().collect();
        assert_eq!(distinct.len(), ids.0.len());
    }
}
