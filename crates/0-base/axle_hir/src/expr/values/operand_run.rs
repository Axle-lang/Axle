//! When an expression runs the operands it holds.
//!
//! ```text
//!  f(a, b)      InPlace       both, once, whenever the expression runs
//!  a && b       OnSomePaths   `a` always, `b` on one path
//!  { s; v }     InItsBlock    the statements of a block of its own
//!  () => v      Apart         when it is called, or on another task
//! ```
//!
//! A pass that moves a value ahead of its expression, or that reads "this ran"
//! off an operand, asks here. Moving a value out of an operand that may not run
//! runs a call the program skips; believing one ran settles a join nobody made.

use crate::expr::{HirExpr, HirExprKind};

/// When an expression runs the operands it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperandRun {
    /// All of them, once, whenever the expression itself runs.
    InPlace,
    /// The first always, the others on some paths: a short-circuit, a choice.
    OnSomePaths,
    /// In place, as the statements of a block of its own.
    InItsBlock,
    /// At another time than the statement that holds the expression: a closure when
    /// it is called, a launch on its task, a coroutine or a join when it is resumed.
    ///
    /// The arguments of a launch, a coroutine and a join are evaluated in place, and
    /// are counted apart all the same: a reader then refuses a flag or a hoist, which
    /// costs a leak or an optimisation, never a release run twice.
    Apart,
}

impl HirExprKind {
    /// When this expression runs its operands. `x?.f` runs `x` in place: what it may
    /// skip is the read, not an operand.
    ///
    /// Enumerated with no wildcard: every reader's unsafe default is
    /// [`OperandRun::InPlace`], so a new kind must break this match rather than
    /// inherit it.
    pub fn operand_run(&self) -> OperandRun {
        match self {
            HirExprKind::LogicBinary(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_) => OperandRun::OnSomePaths,
            HirExprKind::Block(_) => OperandRun::InItsBlock,
            HirExprKind::Closure(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => OperandRun::Apart,
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => OperandRun::InPlace,
        }
    }

    /// `true` when every operand runs, once, whenever the expression does.
    pub fn runs_every_operand(&self) -> bool {
        self.operand_run() == OperandRun::InPlace
    }

    /// `true` when the node's code runs at another time than its statement.
    pub fn runs_apart_from_its_statement(&self) -> bool {
        self.operand_run() == OperandRun::Apart
    }

    /// The operand of a short-circuit or a choice that runs on every path: its left
    /// side, its condition, its scrutinee.
    ///
    /// `None` for a `match type`, whose scrutinee is a type, and for every
    /// expression that skips no operand.
    // Every other kind skips no operand: `operand_run` is the exhaustive list.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn operand_ahead_of_the_choice(&self) -> Option<&HirExpr> {
        match self {
            HirExprKind::LogicBinary(test) => Some(&test.lhs),
            HirExprKind::NullCoalesce(choice) => Some(&choice.lhs),
            HirExprKind::Ternary(choice) => Some(&choice.cond),
            HirExprKind::Match(choice) => Some(&choice.scrutinee),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::LogicOp;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::SpawnRuntime;

    use crate::expr::{
        HirConditional, HirLogicBinary, HirMatch, HirMatchArm, HirMatchType, HirNullCoalesce,
        HirSpawn,
    };
    use crate::pattern::HirPattern;
    use crate::stmt::HirBlock;

    use super::*;

    const AHEAD: LocalId = LocalId::new(1);
    const SKIPPED: LocalId = LocalId::new(2);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn read(local: LocalId) -> Box<HirExpr> {
        Box::new(expr(HirExprKind::Local(local)))
    }

    fn logic(op: LogicOp) -> HirExprKind {
        HirExprKind::LogicBinary(HirLogicBinary {
            op,
            lhs: read(AHEAD),
            rhs: read(SKIPPED),
        })
    }

    fn coalesce() -> HirExprKind {
        HirExprKind::NullCoalesce(HirNullCoalesce {
            lhs: read(AHEAD),
            rhs: read(SKIPPED),
            branchless: false,
        })
    }

    fn ternary() -> HirExprKind {
        HirExprKind::Ternary(HirConditional {
            cond: read(AHEAD),
            then_expr: read(SKIPPED),
            else_expr: read(SKIPPED),
        })
    }

    fn match_with_a_guard() -> HirExprKind {
        HirExprKind::Match(HirMatch {
            scrutinee: read(AHEAD),
            arms: vec![HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: Some(*read(SKIPPED)),
                body: *read(SKIPPED),
                span: Span::dummy(),
            }],
        })
    }

    fn match_type() -> HirExprKind {
        HirExprKind::MatchType(HirMatchType {
            scrutinee_ty: HirType::I32,
            arms: Vec::new(),
        })
    }

    fn launch() -> HirExprKind {
        HirExprKind::Spawn(HirSpawn::launch(read(AHEAD), SpawnRuntime::Task))
    }

    #[test]
    fn test_operand_run_of_each_choice_is_on_some_paths() {
        let choices = [
            logic(LogicOp::And),
            logic(LogicOp::Or),
            coalesce(),
            ternary(),
            match_with_a_guard(),
            match_type(),
        ];
        for choice in choices {
            assert_eq!(choice.operand_run(), OperandRun::OnSomePaths, "{choice:?}");
            assert!(!choice.runs_every_operand(), "{choice:?}");
            assert!(!choice.runs_apart_from_its_statement(), "{choice:?}");
        }
    }

    /// The operand that runs on every path is the first one, never one of those a path
    /// may skip: a reader takes it for "this ran".
    #[test]
    fn test_operand_ahead_of_the_choice_is_the_one_no_path_skips() {
        let choices = [
            logic(LogicOp::And),
            logic(LogicOp::Or),
            coalesce(),
            ternary(),
            match_with_a_guard(),
        ];
        for choice in choices {
            let ahead = choice.operand_ahead_of_the_choice();
            assert_eq!(
                ahead.and_then(HirExpr::reads_local),
                Some(AHEAD),
                "{choice:?}"
            );
        }
    }

    /// Both skip an operand or run it elsewhere, and neither has one that always ran.
    #[test]
    fn test_operand_ahead_of_the_choice_refuses_what_has_none() {
        let without = [match_type(), launch(), HirExprKind::Local(AHEAD)];
        for kind in without {
            assert!(kind.operand_ahead_of_the_choice().is_none(), "{kind:?}");
        }
    }

    #[test]
    fn test_operand_run_tells_a_block_from_a_launch() {
        let block = HirExprKind::Block(Box::new(HirBlock::new(Vec::new(), Span::dummy())));
        assert_eq!(block.operand_run(), OperandRun::InItsBlock);
        assert!(!block.runs_apart_from_its_statement());

        assert_eq!(launch().operand_run(), OperandRun::Apart);
        assert!(launch().runs_apart_from_its_statement());
    }

    #[test]
    fn test_operand_run_of_a_cast_a_field_read_and_a_leaf_is_in_place() {
        let address = HirExprKind::AddrOf(read(AHEAD));
        let deref = HirExprKind::Deref(read(AHEAD));
        for kind in [address, deref, HirExprKind::Local(AHEAD)] {
            assert!(kind.runs_every_operand(), "{kind:?}");
        }
    }
}
