//! The locals that move in step with a loop's induction variable.
//!
//! # Pipeline role
//!
//! [`super::index`] asks of an index expression whether it walks a table in
//! order. The loop's own variable answers yes, and so does a second counter the
//! body advances by a constant each turn: `source = source + 3` beside
//! `for (x of 0..width)` reads a stride-3 table as sequentially as `x` reads a
//! stride-1 one. Classifying that counter as "some other local" files a walk as
//! a scatter.
//!
//! # What counts as a follower
//!
//! A local qualifies when all of these hold in the loop body:
//!
//! - one top-level statement steps it by a literal (`x = x + c`, `x = c + x`,
//!   `x = x - c`, `x += c`, `x -= c`, `x++`, `x--`);
//! - no other statement writes it or takes its address, at any depth;
//! - it is not declared inside the body, where it would restart each turn.
//!
//! # Which way it errs
//!
//! The answer feeds an advisory directive, so a wrong *yes* costs a lost boost
//! and a wrong *no* a spurious one. The recogniser says no whenever a shape is
//! not exactly the one above, and over-reports writes (`binding_writes` counts
//! an address-take as a write).
//!
//! A follower is **not** the loop variable: it cannot be substituted by
//! `variable + k` to name a later iteration's value. A pass that re-emits an
//! index must keep asking [`LoopInductions::own`], which holds the loop's own
//! variable only.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, CompoundOp};

use axle_hir::expr::{HirCompoundExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

/// The locals a loop reads as "where this iteration is".
#[derive(Debug, Clone)]
pub struct LoopInductions {
    /// The loop's own variable.
    primary: LocalId,
    /// Locals the body steps by a literal exactly once per turn.
    followers: Vec<LocalId>,
}

impl LoopInductions {
    /// Only the loop's own variable: nothing the body does is read as a second
    /// counter.
    pub fn own(primary: LocalId) -> Self {
        Self {
            primary,
            followers: Vec::new(),
        }
    }

    /// The loop's own variable and every local `body` steps in lockstep with it.
    pub fn of_loop(primary: LocalId, body: &HirBlock) -> Self {
        // A block's parts, in order: its statements, then its tail expression.
        let tail_position = body.stmts.len();
        let statement_steps = body
            .stmts
            .iter()
            .enumerate()
            .filter_map(|(position, stmt)| StepUpdate::of(stmt).map(|step| (position, step)));
        let tail_step = body
            .result
            .as_deref()
            .and_then(StepUpdate::of_expr)
            .map(|step| (tail_position, step));
        let steps: Vec<(usize, StepUpdate)> = statement_steps.chain(tail_step).collect();

        // The write sets cost a walk of the whole body; a body that steps nothing
        // never pays it.
        if steps.is_empty() {
            return Self::own(primary);
        }

        let mut part_writes: Vec<_> = body.stmts.iter().map(HirStmt::binding_writes).collect();
        part_writes.extend(body.result.as_deref().map(HirExpr::binding_writes));

        let mut followers = Vec::new();
        for (position, step) in steps {
            let written_elsewhere = part_writes
                .iter()
                .enumerate()
                .any(|(other, writes)| other != position && writes.locals.contains(&step.local));

            let declared_inside = body.stmts.iter().any(|stmt| {
                matches!(&stmt.kind, HirStmtKind::VariableDecl(decl) if decl.local == step.local)
            });

            if step.local != primary && !written_elsewhere && !declared_inside {
                followers.push(step.local);
            }
        }
        Self { primary, followers }
    }

    /// `true` when `local` is the loop's variable or one of its followers.
    pub fn advances_with_loop(&self, local: LocalId) -> bool {
        local == self.primary || self.followers.contains(&local)
    }
}

/// A statement that moves one local by a literal: the candidate shape of a
/// follower, before the write count is checked.
struct StepUpdate {
    local: LocalId,
}

impl StepUpdate {
    fn of(stmt: &HirStmt) -> Option<Self> {
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            return None;
        };
        Self::of_expr(expr)
    }

    /// The local `expr` steps, when `expr` is a write of one of the step forms.
    ///
    /// A step whose arithmetic wraps is admitted: the question is the order in
    /// which addresses are visited from one turn to the next, not a count that
    /// only grows, which is the stricter reading a trip count needs.
    fn of_expr(expr: &HirExpr) -> Option<Self> {
        let (target, steps) = match &expr.kind {
            HirExprKind::Assign(assign) => (&assign.target, StepForm::Assigned(&assign.value)),
            HirExprKind::Compound(compound) => (&compound.target, StepForm::Compound(compound)),
            HirExprKind::IncDec(inc_dec) => (&inc_dec.target, StepForm::ByOne),
            _ => return None,
        };

        let &HirLValue::Local(local) = target else {
            return None;
        };
        steps.is_literal_step_of(local).then_some(Self { local })
    }
}

/// The three spellings of a write that may step a local.
enum StepForm<'h> {
    /// `x = value`.
    Assigned(&'h HirExpr),
    /// `x op= value`.
    Compound(&'h HirCompoundExpr),
    /// `x++`, `x--` and their prefix forms.
    ByOne,
}

impl StepForm<'_> {
    /// Whether this write moves `local` by a literal.
    fn is_literal_step_of(&self, local: LocalId) -> bool {
        match self {
            StepForm::Assigned(_) => self.is_assigned_local_moved_by_literal(local),
            StepForm::Compound(compound) => {
                let additive =
                    matches!(compound.op, CompoundOp::Arith(ArithOp::Add | ArithOp::Sub));
                additive && matches!(compound.value.kind, HirExprKind::IntLiteral(_))
            }
            StepForm::ByOne => true,
        }
    }

    /// The assigned value is `local + literal`, `literal + local` or
    /// `local - literal`; any other form is not an assignment.
    fn is_assigned_local_moved_by_literal(&self, local: LocalId) -> bool {
        let StepForm::Assigned(value) = self else {
            return false;
        };
        let HirExprKind::ArithBinary(binary) = &value.kind else {
            return false;
        };

        let names_local = |e: &HirExpr| matches!(e.kind, HirExprKind::Local(id) if id == local);
        let is_literal = |e: &HirExpr| matches!(e.kind, HirExprKind::IntLiteral(_));
        match binary.op {
            ArithOp::Add => {
                (names_local(&binary.lhs) && is_literal(&binary.rhs))
                    || (is_literal(&binary.lhs) && names_local(&binary.rhs))
            }
            ArithOp::Sub => names_local(&binary.lhs) && is_literal(&binary.rhs),
            ArithOp::Mul | ArithOp::Div | ArithOp::Mod => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::{HirArithBinary, HirAssignExpr};
    use axle_hir::stmt::HirVariableDecl;

    use super::*;

    const LOOP_VARIABLE: LocalId = LocalId::new(0);
    const STEPPED: LocalId = LocalId::new(1);
    const OTHER: LocalId = LocalId::new(2);
    const STRIDE: i128 = 3;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn local(id: LocalId) -> HirExpr {
        expr(HirExprKind::Local(id))
    }

    fn literal() -> HirExpr {
        expr(HirExprKind::IntLiteral(STRIDE))
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        expr(HirExprKind::ArithBinary(HirArithBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::Signed,
            div: Default::default(),
            exactness: Default::default(),
        }))
    }

    fn statement(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn assignment(target: LocalId, value: HirExpr) -> HirExpr {
        expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(target),
            value: Box::new(value),
        }))
    }

    fn assign(target: LocalId, value: HirExpr) -> HirStmt {
        statement(assignment(target, value))
    }

    fn body(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn follows(stmts: Vec<HirStmt>) -> bool {
        LoopInductions::of_loop(LOOP_VARIABLE, &body(stmts)).advances_with_loop(STEPPED)
    }

    fn step_by_literal() -> HirStmt {
        assign(STEPPED, arith(ArithOp::Add, local(STEPPED), literal()))
    }

    #[test]
    fn test_of_loop_loop_variable_advances_with_loop() {
        let inductions = LoopInductions::of_loop(LOOP_VARIABLE, &body(vec![]));
        assert!(inductions.advances_with_loop(LOOP_VARIABLE));
        assert!(!inductions.advances_with_loop(OTHER));
    }

    #[test]
    fn test_of_loop_local_stepped_by_a_literal_once_is_a_follower() {
        assert!(follows(vec![step_by_literal()]));
    }

    #[test]
    fn test_of_loop_literal_on_the_left_and_subtraction_are_followers() {
        let literal_first = assign(STEPPED, arith(ArithOp::Add, literal(), local(STEPPED)));
        let subtracted = assign(STEPPED, arith(ArithOp::Sub, local(STEPPED), literal()));
        assert!(follows(vec![literal_first]));
        assert!(follows(vec![subtracted]));
    }

    #[test]
    fn test_of_loop_compound_addition_is_a_follower() {
        let compound = statement(expr(HirExprKind::Compound(HirCompoundExpr {
            op: CompoundOp::Arith(ArithOp::Add),
            target: HirLValue::Local(STEPPED),
            value: Box::new(literal()),
            exactness: Default::default(),
        })));
        assert!(follows(vec![compound]));
    }

    /// The last statement of a block may sit in its tail expression.
    #[test]
    fn test_of_loop_step_in_the_tail_expression_is_a_follower() {
        let tail = assignment(STEPPED, arith(ArithOp::Add, local(STEPPED), literal()));
        let block = HirBlock {
            stmts: vec![],
            result: Some(Box::new(tail)),
            span: Span::dummy(),
        };
        assert!(LoopInductions::of_loop(LOOP_VARIABLE, &block).advances_with_loop(STEPPED));
    }

    #[test]
    fn test_of_loop_step_in_the_tail_and_in_a_statement_is_not_a_follower() {
        let tail = assignment(STEPPED, arith(ArithOp::Add, local(STEPPED), literal()));
        let block = HirBlock {
            stmts: vec![step_by_literal()],
            result: Some(Box::new(tail)),
            span: Span::dummy(),
        };
        assert!(!LoopInductions::of_loop(LOOP_VARIABLE, &block).advances_with_loop(STEPPED));
    }

    #[test]
    fn test_of_loop_local_stepped_twice_is_not_a_follower() {
        assert!(!follows(vec![step_by_literal(), step_by_literal()]));
    }

    #[test]
    fn test_of_loop_local_also_written_in_a_nested_block_is_not_a_follower() {
        let nested = HirStmt::new(
            HirStmtKind::Block(body(vec![assign(STEPPED, literal())])),
            Span::dummy(),
        );
        assert!(!follows(vec![step_by_literal(), nested]));
    }

    #[test]
    fn test_of_loop_local_stepped_by_another_local_is_not_a_follower() {
        let by_local = assign(STEPPED, arith(ArithOp::Add, local(STEPPED), local(OTHER)));
        assert!(!follows(vec![by_local]));
    }

    #[test]
    fn test_of_loop_local_scaled_by_a_literal_is_not_a_follower() {
        let scaled = assign(STEPPED, arith(ArithOp::Mul, local(STEPPED), literal()));
        assert!(!follows(vec![scaled]));
    }

    #[test]
    fn test_of_loop_local_declared_inside_the_body_is_not_a_follower() {
        let declaration = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: STEPPED,
                name: "stepped".into(),
                ty: HirType::I32,
                init: Some(literal()),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        assert!(!follows(vec![declaration, step_by_literal()]));
    }
}
