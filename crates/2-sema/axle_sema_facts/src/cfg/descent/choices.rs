//! A `match` whose arms are paths of the body.
//!
//! ```text
//!    match s {                    s
//!        P if g => a,             │
//!        Q => b,                  P ──no──────┐
//!    }                            │yes        │
//!                                 g ──no──► (join) ► Q
//!                                 │yes               │yes
//!                                 a ───► (join) ◄─── b
//! ```
//!
//! A statement that is a `match`, and a block's tail that is one, each run a single arm
//! and nothing else, so their arms are wired like those of an `if`. A `match` some other
//! expression reads stays inside the node of that expression.
//!
//! Entry: the `match`, at the point its scrutinee is evaluated. Exit: the join of its
//! arms. No path skips them all: lowering refuses a `match` that leaves a value out.

use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchArm};

use axle_sema_kernel::graph::build::{BranchArms, Frontier};

use super::{Descend, Descent, Part};

impl<D: Descend> Descent<'_, D> {
    pub(super) fn choice(&mut self, choice: &HirMatch, entry: Frontier) -> Frontier {
        let mut untaken = self.leaf(Part::Expr(&choice.scrutinee), &entry);
        let mut tails = Vec::with_capacity(choice.arms.len());
        for arm in &choice.arms {
            let test = self.arm_test(arm, &untaken);
            tails.push(self.arm_body(&arm.body, test.then_arm));
            untaken = test.else_arm;
        }
        self.join(&tails)
    }

    /// A block's trailing expression: a node of its own, or the arms of a `match`.
    pub(super) fn tail(&mut self, tail: &HirExpr, entry: Frontier) -> Frontier {
        match &tail.kind {
            HirExprKind::Match(choice) => self.choice(choice, entry),
            _ => self.leaf(Part::Tail(tail), &entry),
        }
    }

    /// An arm is taken when its pattern matches and its guard holds. Either failing
    /// leads to the next arm.
    fn arm_test(&mut self, arm: &HirMatchArm, entry: &Frontier) -> BranchArms {
        let matched = self.open_branch(Part::Pattern(&arm.pattern), entry);
        let Some(guard) = &arm.guard else {
            return matched;
        };
        let guarded = self.open_branch(Part::Expr(guard), &matched.then_arm);
        BranchArms {
            then_arm: guarded.then_arm,
            else_arm: self.join(&[matched.else_arm, guarded.else_arm]),
        }
    }

    fn arm_body(&mut self, body: &HirExpr, entry: Frontier) -> Frontier {
        match &body.kind {
            HirExprKind::Block(block) => self.block(block, entry),
            _ => self.tail(body, entry),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::stmt::HirStmtKind;

    use axle_sema_kernel::graph::build::BuiltCfg;

    use crate::cfg::descent::descend;
    use crate::test_support::analyze_code;

    use super::*;

    /// Names each node after the part it stands for.
    struct Named;

    impl Descend for Named {
        type Node = &'static str;

        fn node(&mut self, part: Part<'_>) -> &'static str {
            match part {
                Part::Stmt(stmt) if matches!(stmt.kind, HirStmtKind::VariableDecl(_)) => "let",
                Part::Stmt(stmt) if matches!(stmt.kind, HirStmtKind::Return(_)) => "return",
                Part::Stmt(_) => "stmt",
                Part::Expr(_) => "value",
                Part::Tail(_) => "tail",
                Part::Pattern(_) => "pattern",
                Part::Synthetic => "join",
            }
        }
    }

    const PRELUDE: &str = "class Cell { pub v : i64; Cell() { self.v = 0; } }\n";

    /// The graph of a function whose body is `body`.
    fn graph(body: &str) -> BuiltCfg<&'static str> {
        let source = format!("{PRELUDE}fn probe(mut o : Cell, a : i64) : i64 {{ {body} }}\n");
        let program = analyze_code(&source).expect("the fixture must compile");
        let probe = program
            .functions
            .iter()
            .find(|function| function.name == "probe")
            .expect("the fixture declares probe");
        descend(&probe.body, &mut Named).expect("the body is modellable")
    }

    fn count(graph: &BuiltCfg<&'static str>, name: &str) -> usize {
        graph.nodes().iter().filter(|node| **node == name).count()
    }

    /// What leads to the `nth` node called `name`, sorted.
    fn before(graph: &BuiltCfg<&'static str>, name: &str, nth: usize) -> Vec<&'static str> {
        let (node, _) = graph
            .nodes()
            .iter()
            .enumerate()
            .filter(|(_, node)| **node == name)
            .nth(nth)
            .expect("the graph has that node");
        let mut names: Vec<_> = graph.preds()[node]
            .iter()
            .map(|&pred| graph.nodes()[pred])
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn test_choice_each_pattern_is_tried_after_the_one_before_it_failed() {
        let graph = graph(
            "match a { 1 => { o.v = 5; }, 2 => { o.v = 6; }, _ => { o.v = 7; }, } return o.v;",
        );
        assert_eq!(count(&graph, "pattern"), 3);
        assert_eq!(before(&graph, "pattern", 0), ["value"]);
        assert_eq!(before(&graph, "pattern", 1), ["pattern"]);
        assert_eq!(before(&graph, "pattern", 2), ["pattern"]);
    }

    /// Three paths and no fourth that skips the arms.
    #[test]
    fn test_choice_only_the_arms_reach_what_follows() {
        let graph = graph(
            "match a { 1 => { o.v = 5; }, 2 => { o.v = 6; }, _ => { o.v = 7; }, } return o.v;",
        );
        let before_the_join = before(&graph, "join", 0);
        assert_eq!(before_the_join.len(), 3);
        assert!(!before_the_join.contains(&"pattern"), "{before_the_join:?}");
        assert_eq!(before(&graph, "return", 0), ["join"]);
    }

    #[test]
    fn test_choice_a_guard_that_fails_leads_to_the_next_arm() {
        let graph =
            graph("match a { 1 if o.v > 3 => { o.v = 5; }, _ => { o.v = 7; }, } return o.v;");
        assert_eq!(before(&graph, "join", 0), ["pattern", "value"]);
        assert_eq!(before(&graph, "pattern", 1), ["join"]);
    }

    #[test]
    fn test_choice_an_arm_that_returns_does_not_reach_the_join() {
        let graph = graph("match a { 1 => { return 4; }, _ => { o.v = 7; }, } return o.v;");
        assert_eq!(count(&graph, "return"), 2);
        assert_eq!(before(&graph, "join", 0).len(), 1);
    }

    #[test]
    fn test_choice_nothing_follows_arms_that_all_return() {
        let graph = graph("o.v = 3; match a { 1 => { return 4; }, _ => { return o.v; }, }");
        assert_eq!(count(&graph, "join"), 0);
    }

    #[test]
    fn test_choice_an_arm_that_is_a_match_is_wired_in_turn() {
        let graph = graph(
            "match a { 1 => match o.v { 0 => { o.v = 5; }, _ => { o.v = 6; }, }, \
             _ => { o.v = 7; }, } return o.v;",
        );
        assert_eq!(count(&graph, "pattern"), 4);
        assert_eq!(count(&graph, "join"), 2);
    }

    /// The value of the choice is read, so the choice is part of the node that reads it.
    #[test]
    fn test_choice_a_match_something_reads_stays_in_its_node() {
        let graph = graph("let n = o.v + match a { 1 => o.v, _ => a, }; o.v = n; return n;");
        assert_eq!(count(&graph, "pattern"), 0);
        assert!(graph.preds().iter().all(|preds| preds.len() <= 1));
    }
}
