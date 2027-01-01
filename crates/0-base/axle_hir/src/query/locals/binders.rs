//! Which locals a subtree binds — the one answer to "is this name declared
//! inside here".
//!
//! A pass that moves code out of a block (a loop-invariant hoist, a prefetch at
//! the head of a loop body) must not carry a read of a name above the place
//! that binds it: codegen has no slot for it there. Every binder form is named
//! here, so a pass that asks cannot miss one a later lowering introduces.
//!
//! Entry: any block. Exit: every local a `let` (a `for` header's and a `try`
//! resource's included), a `for-of` pattern, a `match` arm's pattern or a
//! `catch` clause binds, at any depth. A closure's body is a function of its
//! own and binds nothing in the block.

use std::collections::HashSet;
use std::slice;

use axle_hir_core::ids::LocalId;

use crate::expr::{HirExpr, HirExprKind, HirMatchArm};
use crate::query::Probe;
use crate::stmt::{HirBlock, HirCatchClause, HirForPattern, HirStmt, HirStmtKind};
use crate::visitor::{
    walk_hir_block, walk_hir_catch_clause, walk_hir_match_arm, walk_hir_stmt, HirVisit,
};

impl HirExpr {
    /// Whether a choice has an arm that is a block which only fills a name
    /// ([`HirBlock::name_it_only_fills`]), in this choice or in one of its arms.
    pub fn fills_a_name_in_an_arm(&self) -> bool {
        self.has_an_arm_that(Self::only_fills_a_name)
    }

    /// Whether a choice has an arm that runs statements before it gives a value of its
    /// own, in this choice or in one of its arms. The block an array literal lowers to is
    /// the literal, and one that yields a name from outside builds nothing: that name
    /// already owns the value.
    pub fn builds_its_value_in_an_arm(&self) -> bool {
        self.has_an_arm_that(|arm| {
            let HirExprKind::Block(block) = &arm.kind else {
                return false;
            };
            let gives_a_value_of_its_own =
                block.result.is_some() && !block.yields_a_name_from_outside();
            gives_a_value_of_its_own && !arm.is_an_array_literal_block()
        })
    }

    /// Whether an arm of a choice, or of a choice it gives, `is` as asked. Each arm that
    /// gives a value must give it at the type of the choice.
    fn has_an_arm_that(&self, is: fn(&HirExpr) -> bool) -> bool {
        let Some(arms) = self.arms_that_end_apart() else {
            return false;
        };
        let mut giving = arms.iter().filter(|arm| !arm.leaves_join());
        giving.all(|arm| arm.ty == self.ty)
            && arms.iter().any(|arm| is(arm) || arm.has_an_arm_that(is))
    }

    /// The locals a `let` declares inside this expression, at any depth. What a pattern
    /// or a `catch` binds is left out: another owner put it there.
    pub fn locals_declared_within(&self) -> HashSet<LocalId> {
        let mut binders = Binders::default();
        binders.visit_expr(self);
        binders.declared
    }

    /// Whether this is a block which only fills a name ([`HirBlock::name_it_only_fills`]).
    pub fn only_fills_a_name(&self) -> bool {
        matches!(&self.kind, HirExprKind::Block(block) if block.name_it_only_fills().is_some())
    }

    /// Whether every value `self` can be is a local `bound` does not hold. An array literal
    /// is a value of its own, whatever its elements name.
    fn is_always_a_name_out_of(&self, bound: &HashSet<LocalId>) -> bool {
        if let Some(name) = self.reads_local_under_casts() {
            return !bound.contains(&name);
        }
        let mut names_only = true;
        let is_a_choice = self.peel_casts().for_each_value_out(|value| {
            names_only &= value.is_always_a_name_out_of(bound);
        });
        is_a_choice && names_only
    }
}

impl HirBlock {
    /// The locals a `let` declares in this block, at any depth. What a pattern or a `catch`
    /// binds is left out: another owner put it there.
    pub fn locals_declared_within(&self) -> HashSet<LocalId> {
        let mut binders = Binders::default();
        binders.visit_block(self);
        binders.declared
    }

    /// The name the block declares without a value, fills and yields, when it holds
    /// nothing else until its end: `{ let made : T; try { made = f(); } …; made }`.
    ///
    /// Such a block only groups the statements that fill the name, none of which reads
    /// it. Standing in the enclosing list, they run the same, and no other release moves.
    pub fn name_it_only_fills(&self) -> Option<LocalId> {
        let yielded = self.result.as_deref()?.reads_local_under_casts()?;
        let mut scoped = self
            .stmts
            .iter()
            .filter(|stmt| stmt.kind.owns_scope_state());
        let declared = scoped.next()?.as_variable_decl()?;

        let holds_nothing_else = scoped.next().is_none();
        let starts_empty = declared.local == yielded && declared.init.is_none();
        let is_read = self.stmts.iter().any(|stmt| {
            stmt.any_expr(|read| Probe::found_when(read.reads_local() == Some(yielded)))
        });
        (holds_nothing_else && starts_empty && !is_read).then_some(yielded)
    }

    /// Whether the block yields a local declared around it, under any cast and through
    /// any choice: `{ t = make(); t }` and `{ log(); c ? t : u }`, not `{ let t = make(); t }`.
    pub fn yields_a_name_from_outside(&self) -> bool {
        let bound_within = self.locals_bound_within();
        let tail = self.result.as_deref();
        tail.is_some_and(|value| value.is_always_a_name_out_of(&bound_within))
    }

    /// Every local this block binds, at any depth.
    pub fn locals_bound_within(&self) -> HashSet<LocalId> {
        let Binders {
            declared,
            caught,
            by_pattern,
        } = Binders::of(self);
        declared
            .into_iter()
            .chain(caught)
            .chain(by_pattern)
            .collect()
    }

    /// The locals a `for-of` pattern or a `match` arm's pattern binds, at any
    /// depth.
    ///
    /// The construct stores each one as it binds it, and the name lives for one
    /// turn or one arm. No statement of the body writes it, so a pass that moves
    /// locals to other storage finds no store to move with it.
    pub fn locals_bound_by_patterns(&self) -> HashSet<LocalId> {
        Binders::of(self).by_pattern
    }

    /// The locals this block declares, at any depth, with a buffer of scalars
    /// allocated at the declaration (`let out : i64[] = new i64[n];`).
    ///
    /// What the declaration says, and only that: a later store or a second name
    /// is the caller's question, asked of the uses.
    pub fn locals_declared_with_new_scalar_buffers(&self) -> HashSet<LocalId> {
        let mut declared = NewScalarBuffers {
            locals: HashSet::new(),
        };
        walk_hir_block(&mut declared, self);
        declared.locals
    }
}

/// The walk behind [`HirBlock::locals_declared_with_new_scalar_buffers`].
struct NewScalarBuffers {
    locals: HashSet<LocalId>,
}

impl HirVisit for NewScalarBuffers {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let allocated = decl.init.as_ref().is_some_and(HirExpr::is_array_allocation);
            if allocated && decl.ty.is_scalar_buffer() {
                self.locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

impl HirForPattern {
    /// The locals this pattern binds, in source order.
    pub fn locals(&self) -> &[LocalId] {
        match self {
            HirForPattern::Identifier(local) => slice::from_ref(local),
            HirForPattern::Destructure(locals) => locals,
        }
    }
}

/// The walk behind [`HirBlock::locals_bound_within`], by who stores the name.
#[derive(Default)]
struct Binders {
    /// Bound by a `let`.
    declared: HashSet<LocalId>,
    /// Bound by a `catch` clause.
    caught: HashSet<LocalId>,
    /// Bound by a `for-of` or a `match` arm's pattern.
    by_pattern: HashSet<LocalId>,
}

impl Binders {
    fn of(block: &HirBlock) -> Self {
        let mut binders = Self::default();
        walk_hir_block(&mut binders, block);
        binders
    }
}

impl HirVisit for Binders {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.declared.insert(decl.local);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_for_pattern(&mut self, pattern: &HirForPattern) {
        self.by_pattern.extend(pattern.locals().iter().copied());
    }

    fn visit_match_arm(&mut self, arm: &HirMatchArm) {
        self.by_pattern.extend(arm.pattern.bound_locals());
        walk_hir_match_arm(self, arm);
    }

    fn visit_catch_clause(&mut self, clause: &HirCatchClause) {
        self.caught.insert(clause.variable);
        walk_hir_catch_clause(self, clause);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirAssignExpr, HirConditional, HirExprKind, HirLValue, HirMatch};
    use crate::pattern::HirPattern;
    use crate::stmt::{HirForOfStmt, HirVariableDecl};

    use super::*;

    const DECLARED: LocalId = LocalId::new(1);
    const TURN: LocalId = LocalId::new(2);
    const ARM: LocalId = LocalId::new(3);

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, kind)
    }

    fn declaration() -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: DECLARED,
                name: "declared".to_string(),
                ty: HirType::I32,
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// A `for-of` that binds [`TURN`] around `body`.
    fn loop_around(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(TURN),
                iterable: expr(HirExprKind::IntLiteral(1)),
                body: HirBlock::new(body, sp()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// A `match` whose one arm binds [`ARM`].
    fn choice() -> HirStmt {
        let arm = HirMatchArm {
            pattern: HirPattern::Binding(ARM),
            guard: None,
            body: expr(HirExprKind::Local(ARM)),
            span: sp(),
        };
        let choice = HirMatch {
            scrutinee: Box::new(expr(HirExprKind::IntLiteral(1))),
            arms: vec![arm],
        };
        HirStmt::new(
            HirStmtKind::Expression(expr(HirExprKind::Match(choice))),
            sp(),
        )
    }

    fn block_yielding(value: HirExprKind) -> HirBlock {
        let mut block = HirBlock::new(vec![declaration()], sp());
        block.result = Some(Box::new(expr(value)));
        block
    }

    #[test]
    fn test_yields_a_name_from_outside_tells_its_own_names_apart() {
        assert!(block_yielding(HirExprKind::Local(TURN)).yields_a_name_from_outside());
        assert!(!block_yielding(HirExprKind::Local(DECLARED)).yields_a_name_from_outside());
    }

    /// One arm that gives a name of the block, or a new value, is enough to refuse.
    #[test]
    fn test_yields_a_name_from_outside_asks_every_arm_of_a_choice() {
        let between = |then_value: HirExprKind, else_value: HirExprKind| {
            let choice = HirConditional {
                cond: Box::new(expr(HirExprKind::BoolLiteral(true))),
                then_expr: Box::new(expr(then_value)),
                else_expr: Box::new(expr(else_value)),
            };
            block_yielding(HirExprKind::Ternary(choice)).yields_a_name_from_outside()
        };
        let outer = || HirExprKind::Local(TURN);

        assert!(between(outer(), HirExprKind::Local(ARM)));
        assert!(!between(outer(), HirExprKind::Local(DECLARED)));
        assert!(!between(HirExprKind::IntLiteral(1), outer()));
        let array_of_names = HirExprKind::ArrayInit(vec![expr(outer())]);
        assert!(!between(array_of_names, outer()));
    }

    #[test]
    fn test_yields_a_name_from_outside_refuses_a_block_that_yields_no_name() {
        assert!(!block_yielding(HirExprKind::IntLiteral(1)).yields_a_name_from_outside());
        let silent = HirBlock::new(vec![declaration()], sp());
        assert!(!silent.yields_a_name_from_outside());
    }

    #[test]
    fn test_builds_its_value_in_an_arm_asks_what_the_block_gives() {
        let chosen = |arm: HirBlock| {
            let arm = HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: None,
                body: expr(HirExprKind::Block(Box::new(arm))),
                span: sp(),
            };
            expr(HirExprKind::Match(HirMatch {
                scrutinee: Box::new(expr(HirExprKind::IntLiteral(1))),
                arms: vec![arm],
            }))
        };
        let own_name = block_yielding(HirExprKind::Local(DECLARED));
        let outer_name = block_yielding(HirExprKind::Local(TURN));
        let silent = HirBlock::new(vec![declaration()], sp());

        assert!(chosen(own_name).builds_its_value_in_an_arm());
        assert!(chosen(block_yielding(HirExprKind::IntLiteral(1))).builds_its_value_in_an_arm());
        assert!(!chosen(outer_name).builds_its_value_in_an_arm());
        assert!(!chosen(silent).builds_its_value_in_an_arm());
    }

    #[test]
    fn test_locals_bound_by_patterns_leaves_out_what_a_let_declares() {
        let body = HirBlock::new(vec![loop_around(vec![declaration(), choice()])], sp());
        assert_eq!(body.locals_bound_by_patterns(), HashSet::from([TURN, ARM]));
    }

    #[test]
    fn test_locals_bound_within_counts_every_binder() {
        let body = HirBlock::new(vec![loop_around(vec![declaration(), choice()])], sp());
        assert_eq!(
            body.locals_bound_within(),
            HashSet::from([DECLARED, TURN, ARM])
        );
    }

    fn name(local: LocalId) -> HirExpr {
        expr(HirExprKind::Local(local))
    }

    fn fill() -> HirStmt {
        let store = HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(DECLARED),
            value: Box::new(expr(HirExprKind::IntLiteral(1))),
        });
        HirStmt::new(HirStmtKind::Expression(expr(store)), sp())
    }

    fn yielding(stmts: Vec<HirStmt>, result: HirExpr) -> HirBlock {
        HirBlock::with_result(stmts, result, sp())
    }

    #[test]
    fn test_name_it_only_fills_is_the_empty_name_the_block_yields() {
        let plain = yielding(vec![declaration(), fill()], name(DECLARED));
        assert_eq!(plain.name_it_only_fills(), Some(DECLARED));

        let inner = HirStmt::new(HirStmtKind::Block(HirBlock::new(vec![fill()], sp())), sp());
        let filled_deeper = yielding(vec![declaration(), inner], name(DECLARED));
        assert_eq!(filled_deeper.name_it_only_fills(), Some(DECLARED));
    }

    /// A second name, or a deferred statement, would end later once the block is opened.
    #[test]
    fn test_name_it_only_fills_refuses_a_block_that_holds_something_else() {
        let deferred = HirStmt::new(HirStmtKind::Defer(Box::new(fill())), sp());
        for other in [declaration(), deferred] {
            let block = yielding(vec![declaration(), other, fill()], name(DECLARED));
            assert_eq!(block.name_it_only_fills(), None);
        }
    }

    #[test]
    fn test_name_it_only_fills_refuses_a_name_from_outside_and_one_read_before_the_end() {
        let outside = yielding(vec![declaration(), fill()], name(TURN));
        assert_eq!(outside.name_it_only_fills(), None);

        let read = HirStmt::new(HirStmtKind::Expression(name(DECLARED)), sp());
        let read_back = yielding(vec![declaration(), fill(), read], name(DECLARED));
        assert_eq!(read_back.name_it_only_fills(), None);

        let no_value = HirBlock::new(vec![declaration(), fill()], sp());
        assert_eq!(no_value.name_it_only_fills(), None);
    }

    /// A pattern names what its scrutinee holds, so it is no name of the expression.
    #[test]
    fn test_locals_declared_within_leaves_out_what_a_pattern_binds() {
        let body = HirBlock::new(vec![loop_around(vec![declaration()])], sp());
        assert_eq!(body.locals_bound_within(), HashSet::from([DECLARED, TURN]));

        let value = expr(HirExprKind::Block(Box::new(body)));
        assert_eq!(value.locals_declared_within(), HashSet::from([DECLARED]));
    }
}

#[cfg(test)]
#[path = "binders_tests.rs"]
mod binders_tests;
