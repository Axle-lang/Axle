//! The `if` that is a `select` in disguise, and the verdict sema stamps on
//! one whose choice the data decides.
//!
//! An `if` whose arms only assign cheap scalars to locals has no effect of its
//! own: lowered branch-free, both arms' values are computed and one is kept. That
//! is the shape this file recognises ([`HirIfStmt::is_unpredictable_select`]),
//! together with the one property that makes the branch-free form the better
//! one — the condition compares two values loaded from memory, so no static
//! reasoning and no hardware history says which way it goes.
//!
//! Pure shape questions over one node, answered from the node alone. Whether the
//! `if` sits in a loop is the caller's fact, and the verdict lives in
//! [`HirProgram::unpredictable_branches`], keyed by the condition's node id like
//! `cold_if_arms`.
//!
//! **Which way "conservative" runs.** Every refusal here costs a branch LLVM
//! might have turned into a `select`. A stamp on a branch that turns out to be
//! well predicted costs a conditional move where a predicted branch was
//! cheaper — a slower program, never a wrong one: the stamp is a hint LLVM may
//! ignore, and it names only arms that cannot trap, write memory or call.

use std::collections::HashSet;

use crate::expr::{HirAssignExpr, HirExpr, HirExprKind};
use crate::ids::{HirNodeId, LocalId};
use crate::ops::CmpOp;
use crate::program::HirProgram;
use crate::query::collect_local_reads;

use super::{HirBlock, HirElse, HirIfStmt, HirStmtKind};

/// Whether a conditional branch is expected to be taken in a pattern nothing
/// static or dynamic can anticipate.
///
/// Read by codegen to decide whether the branch carries LLVM's `!unpredictable`
/// hint. `Unknown` — the default — states nothing and is what an unrun analysis
/// leaves behind, so a missing verdict costs a missed hint and never
/// correctness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BranchPredictability {
    /// No claim about the branch.
    #[default]
    Unknown,
    /// The branch chooses between two cheap values by comparing two loaded
    /// values: the outcome follows the data, not the control flow.
    Unpredictable,
}

impl HirProgram {
    /// Stamp [`Self::unpredictable_branches`] — the fact's one write door
    /// (CONV-040). `hir_analyses::loops::unpredictable_branch` is the single
    /// pass that concludes it.
    pub fn set_unpredictable_branches(&mut self, branches: HashSet<HirNodeId>) {
        self.unpredictable_branches = branches;
    }

    /// The verdict for the `if` whose condition has node id `condition`.
    pub fn branch_predictability(&self, condition: HirNodeId) -> BranchPredictability {
        if self.unpredictable_branches.contains(&condition) {
            BranchPredictability::Unpredictable
        } else {
            BranchPredictability::Unknown
        }
    }
}

impl HirIfStmt {
    /// `true` when this `if` is a select-able diamond whose choice is
    /// data-dependent.
    ///
    /// Accepted shape, all of it required:
    ///
    /// * every statement of the `then` block, and of a plain `else` block when
    ///   there is one, is `local = value` with a scalar `value` that is a name,
    ///   a literal, or arithmetic over them that cannot trap
    ///   ([`HirExpr::is_repeatable_operand`]) — so both arms can be computed
    ///   speculatively and neither writes memory, calls or loads;
    /// * at least one such assignment exists;
    /// * the condition is an ordering comparison (`< <= > >=`) of two memory
    ///   reads, possibly behind `&&` / `||` guards that are themselves pure
    ///   comparisons of names;
    /// * the condition does not read a local the arms assign. A condition fed by
    ///   its own result is a loop-carried chain (`if a[i] < a[best] { best = i }`,
    ///   a running minimum): the branch is then almost always one way, and
    ///   turning it into a select would add the load's latency to every
    ///   iteration.
    ///
    /// An `else if` chain is refused.
    pub fn is_unpredictable_select(&self) -> bool {
        let Some(mut assigned) = self.then_block.scalar_assignment_targets() else {
            return false;
        };
        match &self.else_arm {
            None => {}
            Some(HirElse::Block(block)) => match block.scalar_assignment_targets() {
                Some(targets) => assigned.extend(targets),
                None => return false,
            },
            Some(HirElse::ElseIf(_)) => return false,
        }
        !assigned.is_empty()
            && self.condition.compares_loaded_values()
            && !collect_local_reads(&self.condition)
                .iter()
                .any(|read| assigned.contains(read))
    }
}

impl HirBlock {
    /// The locals a block assigns, when it does nothing else: each statement is
    /// `local = scalar-pure-value`, the last one possibly parked in `result`.
    /// `None` as soon as one statement is anything different.
    fn scalar_assignment_targets(&self) -> Option<Vec<LocalId>> {
        // Sema parks a block's last statement in `result`; for a statement-position
        // block that parked expression is the final assignment, not a value.
        let parked = self
            .result
            .iter()
            .map(|expr| expr.scalar_local_assignment());
        self.stmts
            .iter()
            .map(|stmt| {
                let HirStmtKind::Expression(expr) = &stmt.kind else {
                    return None;
                };
                expr.scalar_local_assignment()
            })
            .chain(parked)
            .collect()
    }
}

impl HirExpr {
    /// The local `self` assigns when it is `local = value` and `value` is a
    /// scalar a speculative evaluation may compute.
    fn scalar_local_assignment(&self) -> Option<LocalId> {
        let HirExprKind::Assign(HirAssignExpr { target, value }) = &self.kind else {
            return None;
        };
        let local = target.as_local()?;
        (value.ty.is_value_primitive() && value.is_repeatable_operand()).then_some(local)
    }

    /// `true` for an ordering comparison of two memory reads, optionally behind
    /// a chain of `&&` / `||` whose left operands are pure comparisons.
    ///
    /// A guard on the left is a bounds clamp (`r < n && …`): it keeps the loads
    /// on the right from running out of range and is not data-dependent itself.
    fn compares_loaded_values(&self) -> bool {
        if let HirExprKind::CmpBinary(cmp) = &self.kind {
            return cmp.op.orders()
                && cmp.lhs.is_memory_read_value()
                && cmp.rhs.is_memory_read_value();
        }
        if let HirExprKind::LogicBinary(logic) = &self.kind {
            return logic.lhs.is_repeatable_operand() && logic.rhs.compares_loaded_values();
        }
        false
    }

    /// `true` for a value read from an element, a field or a pointee, through
    /// any widening, with no effect anywhere inside it.
    ///
    /// The guarded form a `??` over a nullable read lowers to is accepted as one
    /// read: `if (in bounds) { a[i] } else { 0 }` loads a slot and answers a
    /// literal when it may not. Its guard is the range clamp the `&&` arm above
    /// clears, so the load cannot run out of range; the node is refused by
    /// [`HirExpr::is_read_only_expr`] only because that predicate tracks no
    /// control flow at all.
    fn is_memory_read_value(&self) -> bool {
        let value = self.peel_casts();
        if matches!(
            value.kind,
            HirExprKind::Index(_)
                | HirExprKind::Field(_)
                | HirExprKind::SafeField(_)
                | HirExprKind::Deref(_)
        ) {
            return value.is_read_only_expr();
        }
        let HirExprKind::Ternary(cond) = &value.kind else {
            return false;
        };
        cond.cond.is_read_only_expr()
            && cond.then_expr.is_memory_read_value()
            && cond.else_expr.as_literal().is_some()
    }
}

impl CmpOp {
    /// `true` for `<`, `<=`, `>` and `>=` — the comparisons that sort data.
    /// Equality tests are skewed too often (a sentinel, a miss) to be called
    /// unpredictable from their shape.
    fn orders(self) -> bool {
        match self {
            CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => true,
            CmpOp::Eq | CmpOp::NotEq => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::{HirCmpBinary, HirConditional, HirIndexExpr, HirLogicBinary};
    use crate::ops::LogicOp;
    use crate::program::HirProgram;
    use crate::stmt::HirStmt;
    use crate::ty::HirType;

    const BEST: u32 = 1;
    const CANDIDATE: u32 = 2;
    const BOUND: u32 = 3;
    const ARRAY: u32 = 4;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirType::I64, HirExprKind::Local(LocalId::new(id)))
    }

    /// `array[at]` — a load whose receiver and index are names.
    fn load(at: u32) -> HirExpr {
        expr(
            HirType::I64,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(local(ARRAY)),
                idx: Box::new(local(at)),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: Default::default(),
            }),
        )
    }

    /// `if (at < BOUND) { array[at] } else { 0 }` — the node a `??` over a
    /// nullable read lowers to.
    fn guarded_read(at: u32, default: HirExpr) -> HirExpr {
        expr(
            HirType::I64,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(compare(CmpOp::Less, local(at), local(BOUND))),
                then_expr: Box::new(load(at)),
                else_expr: Box::new(default),
            }),
        )
    }

    fn zero() -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(0))
    }

    fn compare(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        expr(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
        )
    }

    fn guarded(guard: HirExpr, rest: HirExpr) -> HirExpr {
        expr(
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(guard),
                rhs: Box::new(rest),
            }),
        )
    }

    fn assign(target: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(expr(
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: crate::expr::HirLValue::Local(LocalId::new(target)),
                    value: Box::new(value),
                }),
            )),
            Span::dummy(),
        )
    }

    fn if_stmt(condition: HirExpr, then: Vec<HirStmt>) -> HirIfStmt {
        HirIfStmt {
            condition,
            then_block: HirBlock::new(then, Span::dummy()),
            else_arm: None,
        }
    }

    /// `if (a[CANDIDATE] < a[BOUND]) { BEST = CANDIDATE }` — neither load
    /// reads `BEST`.
    fn sift_choice() -> HirIfStmt {
        if_stmt(
            compare(CmpOp::Less, load(CANDIDATE), load(BOUND)),
            vec![assign(BEST, local(CANDIDATE))],
        )
    }

    #[test]
    fn test_is_unpredictable_select_accepts_a_choice_between_two_loads() {
        assert!(sift_choice().is_unpredictable_select());
    }

    #[test]
    fn test_is_unpredictable_select_accepts_a_choice_between_two_guarded_reads() {
        let choice = if_stmt(
            compare(
                CmpOp::Less,
                guarded_read(CANDIDATE, zero()),
                guarded_read(BOUND, zero()),
            ),
            vec![assign(BEST, local(CANDIDATE))],
        );
        assert!(
            choice.is_unpredictable_select(),
            "a `??` read is one load with a default, not a computed value"
        );
    }

    #[test]
    fn test_is_unpredictable_select_refuses_a_guarded_read_without_a_literal_default() {
        let choice = if_stmt(
            compare(
                CmpOp::Less,
                guarded_read(CANDIDATE, local(ARRAY)),
                guarded_read(BOUND, zero()),
            ),
            vec![assign(BEST, local(CANDIDATE))],
        );
        assert!(
            !choice.is_unpredictable_select(),
            "an else arm that names storage is not the guarded read's default"
        );
    }

    #[test]
    fn test_is_unpredictable_select_accepts_a_pure_guard_before_the_loads() {
        let mut choice = sift_choice();
        let guard = compare(CmpOp::Less, local(CANDIDATE), local(BOUND));
        choice.condition = guarded(guard, choice.condition);
        assert!(choice.is_unpredictable_select());
    }

    #[test]
    fn test_is_unpredictable_select_refuses_a_condition_fed_by_its_own_result() {
        let running_minimum = if_stmt(
            compare(CmpOp::Less, load(CANDIDATE), load(BEST)),
            vec![assign(BEST, local(CANDIDATE))],
        );
        assert!(!running_minimum.is_unpredictable_select());
    }

    #[test]
    fn test_is_unpredictable_select_refuses_a_comparison_against_a_name() {
        let against_pivot = if_stmt(
            compare(CmpOp::Less, load(CANDIDATE), local(BOUND)),
            vec![assign(BEST, local(CANDIDATE))],
        );
        assert!(!against_pivot.is_unpredictable_select());
    }

    #[test]
    fn test_is_unpredictable_select_refuses_an_equality_test() {
        let equality = if_stmt(
            compare(CmpOp::Eq, load(CANDIDATE), load(BOUND)),
            vec![assign(BEST, local(CANDIDATE))],
        );
        assert!(!equality.is_unpredictable_select());
    }

    #[test]
    fn test_is_unpredictable_select_refuses_an_arm_that_stores_to_memory() {
        let mut store_arm = sift_choice();
        store_arm.then_block.stmts = vec![HirStmt::new(
            HirStmtKind::Expression(expr(
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: crate::expr::HirLValue::Index {
                        receiver: Box::new(local(ARRAY)),
                        idx: Box::new(local(CANDIDATE)),
                        idx_signedness: Default::default(),
                        check: Default::default(),
                        len_source: Default::default(),
                        bytes: Default::default(),
                    },
                    value: Box::new(local(BOUND)),
                }),
            )),
            Span::dummy(),
        )];
        assert!(!store_arm.is_unpredictable_select());
    }

    #[test]
    fn test_is_unpredictable_select_refuses_an_arm_that_loads() {
        let mut load_arm = sift_choice();
        load_arm.then_block.stmts = vec![assign(BEST, load(CANDIDATE))];
        assert!(!load_arm.is_unpredictable_select());
    }

    #[test]
    fn test_is_unpredictable_select_refuses_an_else_if_chain() {
        let mut chain = sift_choice();
        chain.else_arm = Some(HirElse::ElseIf(Box::new(HirStmt::new(
            HirStmtKind::If(sift_choice()),
            Span::dummy(),
        ))));
        assert!(!chain.is_unpredictable_select());
    }

    #[test]
    fn test_branch_predictability_reads_the_stamped_condition_id() {
        const STAMPED: u32 = 7;
        let mut program = HirProgram::new();
        program.set_unpredictable_branches(HashSet::from([HirNodeId::new(STAMPED)]));
        assert_eq!(
            program.branch_predictability(HirNodeId::new(STAMPED)),
            BranchPredictability::Unpredictable
        );
        assert_eq!(
            program.branch_predictability(HirNodeId::new(STAMPED + 1)),
            BranchPredictability::Unknown
        );
    }
}
