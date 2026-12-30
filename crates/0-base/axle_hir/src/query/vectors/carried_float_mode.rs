//! The float mode an opened body asks of the function it lands in.
//!
//! `@float(strict)` is a promise about a function's own arithmetic, and codegen
//! reads the mode of the function it is emitting. An expression copied into a
//! caller of another mode is therefore emitted under the caller's promise, so a
//! pass that opens a body asks [`CarriedFloatMode::holds_in`] first.
//!
//! Which way it errs: towards a call left closed. A body with no float operation
//! asks nothing, which keeps every accessor open whatever its caller declares.

use axle_hir_core::verdict::FpMode;

use crate::expr::{HirExpr, HirExprKind};
use crate::program::HirFunction;
use crate::query::Probe;

/// What a body needs of the float mode around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarriedFloatMode {
    /// It computes no float: every mode gives the same instructions.
    Any,
    /// Its float operations were written under this mode.
    Only(FpMode),
}

impl CarriedFloatMode {
    /// Whether the body computes in a function of mode `caller` what it computes
    /// in its own.
    #[must_use]
    pub fn holds_in(self, caller: FpMode) -> bool {
        match self {
            CarriedFloatMode::Any => true,
            CarriedFloatMode::Only(own) => own == caller,
        }
    }
}

impl HirFunction {
    /// The float mode a copy of this body must be emitted under.
    pub fn carried_float_mode(&self) -> CarriedFloatMode {
        let computes = |expr: &HirExpr| Probe::found_when(expr.computes_a_float());
        match self.body.any_expr(computes) {
            true => CarriedFloatMode::Only(self.fp_mode),
            false => CarriedFloatMode::Any,
        }
    }
}

impl HirExpr {
    /// Whether this expression itself is an operation the float mode changes. A read, a
    /// literal and a conversion are not; a call may be an intrinsic that is.
    fn computes_a_float(&self) -> bool {
        let is_float = |operand: &HirExpr| operand.ty.is_float_or_float_vector();
        match &self.kind {
            HirExprKind::ArithBinary(arith) => is_float(&arith.lhs) || is_float(&arith.rhs),
            HirExprKind::CmpBinary(cmp) => is_float(&cmp.lhs) || is_float(&cmp.rhs),
            HirExprKind::Unary(unary) => is_float(&unary.operand),
            HirExprKind::Compound(compound) => is_float(&compound.value),
            HirExprKind::IncDec(_) => is_float(self),
            HirExprKind::Call(call) => is_float(self) || call.args.iter().any(is_float),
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
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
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
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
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
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::UnaryOp;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirUnaryExpr;
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn read(ty: HirType) -> HirExpr {
        node(ty, HirExprKind::Local(LocalId::new(0)))
    }

    fn negated(ty: HirType) -> HirExpr {
        let negation = HirUnaryExpr {
            op: UnaryOp::Neg,
            operand: Box::new(read(ty.clone())),
            exactness: Default::default(),
        };
        node(ty, HirExprKind::Unary(negation))
    }

    fn strict_function_returning(value: HirExpr) -> HirFunction {
        let result = HirStmt::new(HirStmtKind::Return(Some(value)), Span::dummy());
        HirFunction {
            body: HirBlock::new(vec![result], Span::dummy()),
            fp_mode: FpMode::Strict,
            ..Default::default()
        }
    }

    #[test]
    fn test_carried_float_mode_is_the_own_mode_of_a_body_that_computes_floats() {
        let lanes = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 4,
        };
        for ty in [HirType::F64, lanes] {
            let mode = strict_function_returning(negated(ty)).carried_float_mode();
            assert_eq!(mode, CarriedFloatMode::Only(FpMode::Strict));
            assert!(mode.holds_in(FpMode::Strict));
            assert!(!mode.holds_in(FpMode::Contract));
            assert!(!mode.holds_in(FpMode::Fast));
        }
    }

    #[test]
    fn test_carried_float_mode_is_any_for_a_read_and_for_integers() {
        for value in [read(HirType::F64), negated(HirType::I32)] {
            let mode = strict_function_returning(value).carried_float_mode();
            assert_eq!(mode, CarriedFloatMode::Any);
            assert!(mode.holds_in(FpMode::Fast));
        }
    }
}
