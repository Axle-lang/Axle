//! Which expressions can be evaluated again elsewhere and answer the same
//! value: no effect, no memory read, no trap, nothing but literals, binding
//! reads and conversions of them under a pure vector constructor.
//!
//! The shape is `axle_hir`'s to classify; whether a binding it reads still
//! holds the same value where the copy lands is the caller's question, since
//! only the caller knows which bindings it left untouched.

use crate::expr::{HirCallTarget, HirExpr, HirExprKind};

impl HirExpr {
    /// Whether this expression is built only from literals, binding reads and
    /// scalar conversions of them, under a vector constructor: evaluating it a
    /// second time reads no memory, writes none and cannot fail.
    ///
    /// A binding read is the value the binding holds. Where that binding is a
    /// parameter passed by address, a bare read is a load through the caller's
    /// storage; the predicate is asked only of constructor operands that are
    /// scalar leaves, which such a parameter (a struct of several leaves) is
    /// not. A caller therefore opens with [`Self::is_vector_constructor`], as
    /// the outliner's rematerialisation does, rather than asking a bare binding.
    ///
    /// Every kind is named, so a new expression kind must decide here whether it
    /// is recomputable rather than inherit `false`.
    pub fn is_recomputable(&self) -> bool {
        match &self.kind {
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::Local(_)
            | HirExprKind::Param(_) => true,
            HirExprKind::Cast(cast) => {
                cast.kind.is_scalar_conversion() && cast.expr.is_recomputable()
            }
            HirExprKind::Call(call) => {
                self.is_vector_constructor() && call.args.iter().all(HirExpr::is_recomputable)
            }
            HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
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
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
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
            | HirExprKind::Error => false,
        }
    }

    /// Whether this expression is a call that builds a vector from scalars
    /// (`splat`, the literal list) and reads nothing else.
    pub fn is_vector_constructor(&self) -> bool {
        let HirExprKind::Call(call) = &self.kind else {
            return false;
        };

        match &call.target {
            HirCallTarget::VectorBuiltin { op, .. } => op.builds_from_scalars(),
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

    use super::*;
    use crate::expr::{HirCallExpr, HirCastExpr, HirFieldExpr};

    const LANES: u32 = 8;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn scalar_param() -> HirExpr {
        expr(HirType::F32, HirExprKind::Param(ParamId::new(0)))
    }

    fn call(target: HirCallTarget, args: Vec<HirExpr>, ty: HirType) -> HirExpr {
        expr(
            ty,
            HirExprKind::Call(HirCallExpr {
                target,
                args,
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn vector(op: VectorOp, args: Vec<HirExpr>) -> HirExpr {
        let shape = VectorShape::new(VectorElem::F32, LANES);
        call(
            HirCallTarget::VectorBuiltin { shape, op },
            args,
            shape.vec(),
        )
    }

    fn cast(kind: CastKind, inner: HirExpr) -> HirExpr {
        expr(
            HirType::F32,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(inner),
                to: HirType::F32,
                kind,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        )
    }

    #[test]
    fn test_is_recomputable_splat_of_a_parameter_and_a_literal_holds() {
        let literal = expr(HirType::F32, HirExprKind::FloatLiteral(2.0));
        assert!(vector(VectorOp::Splat, vec![scalar_param()]).is_recomputable());
        assert!(vector(VectorOp::Splat, vec![literal]).is_recomputable());
    }

    #[test]
    fn test_is_recomputable_literal_list_and_scalar_conversion_hold() {
        let lane = |v: f64| expr(HirType::F32, HirExprKind::FloatLiteral(v));
        let list = vector(VectorOp::LiteralConstruct, vec![lane(1.0), lane(2.0)]);
        assert!(list.is_recomputable());
        let widened = cast(
            CastKind::IntToFloat,
            expr(HirType::I32, HirExprKind::Local(LocalId::new(1))),
        );
        assert!(vector(VectorOp::Splat, vec![widened]).is_recomputable());
    }

    #[test]
    fn test_is_recomputable_refuses_a_read_of_memory() {
        let buffer = expr(HirType::I32, HirExprKind::Local(LocalId::new(1)));
        let index = expr(HirType::I32, HirExprKind::IntLiteral(0));
        assert!(!vector(VectorOp::Load, vec![buffer, index]).is_recomputable());
    }

    #[test]
    fn test_is_recomputable_refuses_a_vector_op_that_is_not_a_constructor() {
        let lanes = vector(VectorOp::Splat, vec![scalar_param()]);
        let fused = vector(VectorOp::Fma, vec![lanes.clone(), lanes.clone(), lanes]);
        assert!(!fused.is_recomputable());
    }

    #[test]
    fn test_is_recomputable_refuses_a_call_and_a_field_among_the_operands() {
        let callee = call(
            HirCallTarget::Function(FunctionId::new(0)),
            Vec::new(),
            HirType::F32,
        );
        assert!(!vector(VectorOp::Splat, vec![callee]).is_recomputable());
        let field = expr(
            HirType::F32,
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(expr(HirType::I32, HirExprKind::SelfExpr)),
                0,
                TypeId::new(1),
            )),
        );
        assert!(!vector(VectorOp::Splat, vec![field]).is_recomputable());
    }

    #[test]
    fn test_is_recomputable_refuses_a_checked_narrowing() {
        let checked = cast(
            CastKind::CheckedIntNarrowing,
            expr(HirType::I32, HirExprKind::IntLiteral(3)),
        );
        assert!(!vector(VectorOp::Splat, vec![checked]).is_recomputable());
    }

    #[test]
    fn test_is_vector_constructor_answers_by_the_op() {
        assert!(vector(VectorOp::Splat, vec![scalar_param()]).is_vector_constructor());
        assert!(!vector(VectorOp::Sum, vec![scalar_param()]).is_vector_constructor());
        assert!(!scalar_param().is_vector_constructor());
    }
}
