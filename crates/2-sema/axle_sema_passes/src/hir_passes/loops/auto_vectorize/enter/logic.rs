//! A test written with `&&`, `||` and `!` over comparisons, as one mask.
//!
//! Entry: a test, and for a select the value it picks when it holds and the one
//! it picks otherwise. Exit: the node holding the test's mask, or the one select
//! choosing between the two for every lane.
//!
//! ```text
//!   a && b     ──►   MaskBinary(And, mask(a), mask(b))
//!   a || b     ──►   MaskBinary(Or,  mask(a), mask(b))
//!   !a         ──►   MaskNot(mask(a))
//!   m          ──►   the temporary a `let m = <test>` bound
//!   a < b      ──►   Compare
//!   flag       ──►   Opaque(Flag): one value for every lane is no test of them
//! ```
//!
//! [`Describer::clause`] is the one reading of what an expression is as a test:
//! [`Describer::mask`] builds from it and [`Describer::is_test`] asks it, so the
//! two cannot disagree about a form.
//!
//! Every clause is evaluated on every lane, where the scalar loop skips the
//! right one after a decisive left one. The engine refuses an operation that
//! can trap, and a load that only the right clause makes.
//!
//! A mask node has the width of the comparison it ends in, and no class: its
//! lane is that of its left operand because the engine compares widths alone.

use axle_hir_core::ops::{CmpOp, LogicOp, UnaryOp};

use axle_hir::expr::{HirCmpBinary, HirExpr, HirExprKind};

use axle_sema_kernel::vectorize::{CompareOp, Expr, ExprId, Lane, MaskOp, TempId, Unsupported};

use super::describer::Describer;
use crate::hir_passes::loops::auto_vectorize::lane;

/// What an expression is, read as a test.
#[derive(Debug)]
enum Clause<'e> {
    /// `a < b`: a comparison, the leaf of every mask.
    Comparison(&'e HirCmpBinary),
    /// `a && b` or `a || b`.
    Join {
        /// Which of the two joins the operands.
        op: MaskOp,
        /// The left clause, always evaluated.
        lhs: &'e HirExpr,
        /// The right clause, which the scalar loop skips after a decisive left.
        rhs: &'e HirExpr,
    },
    /// `!a`.
    Negation(&'e HirExpr),
    /// A read of a mask a `let` already named, in the lane it was bound in.
    Named { temp: TempId, lane: Lane },
    /// A parameter or local no mask names: reassigned, bound to something no
    /// comparison computes, or a value the loop never writes.
    Flag,
    /// Anything else: no test of the lanes.
    NotATest,
}

impl Describer<'_> {
    /// `taken` on the lanes where `test` holds, `otherwise` on the others.
    pub(super) fn select(
        &mut self,
        test: &HirExpr,
        taken: ExprId,
        otherwise: ExprId,
        lane: Lane,
    ) -> ExprId {
        let condition = self.mask(test);
        self.push(
            Expr::Select {
                condition,
                taken,
                otherwise,
            },
            lane,
        )
    }

    /// The lanes where `test` holds.
    ///
    /// Recursion follows the nesting of the test, which the parser's chain and
    /// nesting caps (`limits::MAX_EXPRESSION_CHAIN`, `limits::MAX_PARSE_DEPTH`)
    /// bound before any pass reads it.
    pub(super) fn mask(&mut self, test: &HirExpr) -> ExprId {
        match self.clause(test) {
            Clause::Comparison(comparison) => self.comparison(comparison),
            Clause::Join { op, lhs, rhs } => {
                let lhs = self.mask(lhs);
                let rhs = self.mask(rhs);
                let lane = self.lane_of(lhs);
                self.push(Expr::MaskBinary { op, lhs, rhs }, lane)
            }
            Clause::Negation(operand) => {
                let operand = self.mask(operand);
                let lane = self.lane_of(operand);
                self.push(Expr::MaskNot { operand }, lane)
            }
            Clause::Named { temp, lane } => self.push(Expr::Temp(temp), lane),
            Clause::Flag => self.opaque(Unsupported::Flag),
            Clause::NotATest => self.opaque(Unsupported::Expression),
        }
    }

    /// Whether `e` is a test a mask can name: a comparison, a joined or negated
    /// test, or a read of a mask already named.
    pub(super) fn is_test(&self, e: &HirExpr) -> bool {
        match self.clause(e) {
            Clause::Comparison(_)
            | Clause::Join { .. }
            | Clause::Negation(_)
            | Clause::Named { .. } => true,
            Clause::Flag | Clause::NotATest => false,
        }
    }

    /// What `e` is as a test. The match names every `HirExprKind`, so a new kind
    /// must be classified here before the workspace builds.
    fn clause<'e>(&self, e: &'e HirExpr) -> Clause<'e> {
        match &e.kind {
            HirExprKind::CmpBinary(comparison) => Clause::Comparison(comparison),
            HirExprKind::LogicBinary(logic) => {
                let op = match logic.op {
                    LogicOp::And => MaskOp::And,
                    LogicOp::Or => MaskOp::Or,
                };
                Clause::Join {
                    op,
                    lhs: &logic.lhs,
                    rhs: &logic.rhs,
                }
            }
            HirExprKind::Unary(unary) => match unary.op {
                UnaryOp::LogicalNot => Clause::Negation(&unary.operand),
                UnaryOp::Neg | UnaryOp::BitNot => Clause::NotATest,
            },
            HirExprKind::Local(local) => match self.mask_temp(*local) {
                Some((temp, lane)) => Clause::Named { temp, lane },
                None => Clause::Flag,
            },
            HirExprKind::Param(_) => Clause::Flag,
            HirExprKind::Index(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::Global(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Cast(_)
            | HirExprKind::Match(_)
            | HirExprKind::Call(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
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
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Error => Clause::NotATest,
        }
    }

    /// A comparison as a `Compare` node over the lane its operands share.
    fn comparison(&mut self, comparison: &HirCmpBinary) -> ExprId {
        let Some(lane) = lane::of_type(&comparison.unified_ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        let op = match comparison.op {
            CmpOp::Eq => CompareOp::Eq,
            CmpOp::NotEq => CompareOp::Ne,
            CmpOp::Less => CompareOp::Lt,
            CmpOp::LessEq => CompareOp::Le,
            CmpOp::Greater => CompareOp::Gt,
            CmpOp::GreaterEq => CompareOp::Ge,
        };

        let lhs = self.expr(&comparison.lhs);
        let rhs = self.expr(&comparison.rhs);
        self.push(Expr::Compare { op, lhs, rhs }, lane)
    }
}
