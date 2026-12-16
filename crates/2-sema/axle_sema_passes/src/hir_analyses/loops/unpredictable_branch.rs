//! Per-`if` "this choice follows the data" verdict.
//!
//! Stamps [`axle_hir::program::HirProgram::unpredictable_branches`] with the condition
//! of every loop-resident `if` whose [`HirIfStmt::select_verdict`] is
//! [`axle_hir::stmt::SelectVerdict::DataDecides`]: a diamond whose arms only
//! assign cheap scalars and whose condition compares two loaded values. Codegen
//! reads the verdict and tags the branch with LLVM's `!unpredictable`, which is
//! what lets the optimiser keep the choice a conditional move. Without it the
//! x86 backend rebuilds the branch whenever the select sits on a loop-carried
//! chain, and a branch no predictor can learn then costs a pipeline flush per
//! iteration.
//!
//! Only loop-resident `if`s are stamped: outside a loop the branch runs once
//! per call and its cost is not worth a hint. The shape test is the
//! [`HirIfStmt`]'s own, so this pass owns only the one fact the node cannot see
//! — whether a loop encloses it.
//!
//! Advisory by construction: a missing stamp costs a branch where a
//! conditional move was available, a spurious one costs a conditional move
//! where a predicted branch was cheaper, and neither changes a result. The
//! row is therefore optional, and the stamp is rebuilt from scratch on every
//! run so a body rewritten between two runs cannot keep a stale verdict.
//!
//! Every `if` whose arms only assign cheap scalars files one decision-journal
//! line: the rule that tagged it, or the first premise it lacked ([`verdict`],
//! [`journal`]).

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, HirNodeId};

use axle_hir::program::{HirFunction, HirLambda, HirProgram};
use axle_hir::stmt::{HirIfStmt, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function, walk_hir_lambda, walk_hir_stmt, HirVisit};

use verdict::{BranchSite, BranchVerdict, LoopResidency};

mod journal;
#[cfg(test)]
mod journal_tests;
mod verdict;

/// Stamp every user function and lambda body of `program`.
pub(crate) fn run(program: &mut HirProgram) {
    let mut collector = UnpredictableIfs::default();
    collector.visit_program(program);
    program.set_unpredictable_branches(collector.stamped);
}

/// Collects the condition ids of the `if`s the shape test accepts, tracking how
/// many loops enclose the statement being visited.
#[derive(Default)]
struct UnpredictableIfs {
    loop_depth: u32,
    /// The function being walked; none inside a lambda body.
    function: Option<FunctionId>,
    stamped: HashSet<HirNodeId>,
}

impl HirVisit for UnpredictableIfs {
    fn visit_function(&mut self, function: &HirFunction) {
        self.function = Some(function.id);
        walk_hir_function(self, function);
        self.function = None;
    }

    fn visit_lambda(&mut self, lambda: &HirLambda) {
        // A lambda body runs when it is called, not where it is written: the
        // loops around its definition say nothing about its own iterations,
        // and its verdicts belong to no named function.
        let enclosing_depth = std::mem::take(&mut self.loop_depth);
        let enclosing_function = self.function.take();
        walk_hir_lambda(self, lambda);
        self.loop_depth = enclosing_depth;
        self.function = enclosing_function;
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::If(branch) = &stmt.kind {
            self.consider(branch);
        }
        let is_loop = stmt.kind.as_loop().is_some();
        self.loop_depth += u32::from(is_loop);
        walk_hir_stmt(self, stmt);
        self.loop_depth -= u32::from(is_loop);
    }
}

impl UnpredictableIfs {
    fn residency(&self) -> LoopResidency {
        match self.loop_depth {
            0 => LoopResidency::OutsideLoops,
            _ => LoopResidency::InLoop,
        }
    }

    /// Stamp `branch` when it is an unpredictable choice in a loop, and file the
    /// verdict when its arms are a select-able diamond.
    fn consider(&mut self, branch: &HirIfStmt) {
        let Some(verdict) = BranchVerdict::of(branch, self.residency()) else {
            return;
        };
        if verdict == BranchVerdict::Unpredictable {
            self.stamped.insert(branch.condition.id);
        }
        verdict.file(BranchSite {
            function: self.function,
            condition: branch.condition.id,
        });
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::ops::CmpOp;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::BranchPredictability;

    use axle_hir::expr::{
        HirAssignExpr, HirCmpBinary, HirExpr, HirExprKind, HirIndexExpr, HirLValue,
    };
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirDoWhileStmt, HirForOfStmt, HirForPattern, HirWhileStmt};

    use super::*;

    const BEST: u32 = 1;
    const CANDIDATE: u32 = 2;
    const BOUND: u32 = 3;
    const ARRAY: u32 = 4;
    const CONDITION_ID: u32 = 9;

    fn expr(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(0, HirType::I64, HirExprKind::Local(LocalId::new(id)))
    }

    fn load(at: u32) -> HirExpr {
        expr(
            0,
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

    /// `if (a[CANDIDATE] < a[BOUND]) { BEST = CANDIDATE }`, its condition
    /// carrying [`CONDITION_ID`].
    fn sift_choice() -> HirStmt {
        let condition = expr(
            CONDITION_ID,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(load(CANDIDATE)),
                rhs: Box::new(load(BOUND)),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
        );
        let assignment = expr(
            0,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(BEST)),
                value: Box::new(local(CANDIDATE)),
            }),
        );
        let then_block = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(assignment),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition,
                then_block,
                else_arm: None,
            }),
            Span::dummy(),
        )
    }

    fn program_with_body(body: Vec<HirStmt>) -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(body, Span::dummy()),
            ..Default::default()
        });
        program
    }

    fn in_while(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: expr(0, HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: HirBlock::new(body, Span::dummy()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        )
    }

    fn verdict(program: &HirProgram) -> BranchPredictability {
        program.branch_predictability(HirNodeId::new(CONDITION_ID))
    }

    #[test]
    fn test_run_stamps_a_data_dependent_choice_inside_a_loop() {
        let mut program = program_with_body(vec![in_while(vec![sift_choice()])]);
        run(&mut program);
        assert_eq!(verdict(&program), BranchPredictability::Unpredictable);
    }

    #[test]
    fn test_run_leaves_the_same_choice_outside_any_loop_unstamped() {
        let mut program = program_with_body(vec![sift_choice()]);
        run(&mut program);
        assert_eq!(verdict(&program), BranchPredictability::Unknown);
    }

    #[test]
    fn test_run_drops_a_verdict_the_body_no_longer_earns() {
        let mut program = program_with_body(vec![in_while(vec![sift_choice()])]);
        run(&mut program);
        program.functions[0].body = HirBlock::new(vec![sift_choice()], Span::dummy());
        run(&mut program);
        assert_eq!(verdict(&program), BranchPredictability::Unknown);
    }

    fn in_for_of(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: expr(0, HirType::I64, HirExprKind::IntLiteral(0)),
                body: HirBlock::new(body, Span::dummy()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            Span::dummy(),
        )
    }

    fn in_do_while(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::DoWhile(HirDoWhileStmt {
                body: HirBlock::new(body, Span::dummy()),
                condition: expr(0, HirType::Bool, HirExprKind::BoolLiteral(true)),
                meta: Default::default(),
            }),
            Span::dummy(),
        )
    }

    /// An `if` whose own shape is not the choice under test, wrapping it.
    fn guarded(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: expr(0, HirType::Bool, HirExprKind::BoolLiteral(true)),
                then_block: HirBlock::new(body, Span::dummy()),
                else_arm: None,
            }),
            Span::dummy(),
        )
    }

    /// The choice of [`sift_choice`] with its condition replaced by a comparison
    /// of two locals: nothing is loaded from memory, so nothing is data-dependent.
    fn local_compare_choice() -> HirStmt {
        let mut choice = sift_choice();
        if let HirStmtKind::If(branch) = &mut choice.kind {
            branch.condition = expr(
                CONDITION_ID,
                HirType::Bool,
                HirExprKind::CmpBinary(HirCmpBinary {
                    op: CmpOp::Less,
                    lhs: Box::new(local(CANDIDATE)),
                    rhs: Box::new(local(BOUND)),
                    unified_ty: HirType::I64,
                    signedness: Default::default(),
                }),
            );
        }
        choice
    }

    #[test]
    fn test_run_stamps_a_data_dependent_choice_inside_a_for_of_loop() {
        let mut program = program_with_body(vec![in_for_of(vec![sift_choice()])]);
        run(&mut program);
        assert_eq!(verdict(&program), BranchPredictability::Unpredictable);
    }

    #[test]
    fn test_run_stamps_a_data_dependent_choice_inside_a_do_while_loop() {
        let mut program = program_with_body(vec![in_do_while(vec![sift_choice()])]);
        run(&mut program);
        assert_eq!(verdict(&program), BranchPredictability::Unpredictable);
    }

    /// The descent reaches an `if` nested under another `if`, so the choice is
    /// judged where it sits and not only at the top of a loop body.
    #[test]
    fn test_run_stamps_a_choice_nested_under_another_if_inside_a_loop() {
        let mut program = program_with_body(vec![in_while(vec![guarded(vec![sift_choice()])])]);
        run(&mut program);
        assert_eq!(verdict(&program), BranchPredictability::Unpredictable);
    }

    #[test]
    fn test_run_refuses_a_choice_whose_condition_reads_no_memory() {
        let mut program = program_with_body(vec![in_while(vec![local_compare_choice()])]);
        run(&mut program);
        assert_eq!(verdict(&program), BranchPredictability::Unknown);
    }
}
