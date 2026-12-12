//! The value the constant folder passes around: a type and what it holds.
//!
//! Pipeline role: the operand and the result of every step of the global
//! constant evaluator (`global_const_eval`, `global_const_fold`).
//!
//! Entry: built from a literal, an operator's result or a registered global.
//! Exit: either a well-formed constant — its value is of the kind its type
//! names, an integer sits inside its type's window, an `f32` holds a single
//! precision value — or [`FoldedConst::poison`], built only after a diagnostic
//! was reported.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::program::HirConstValue;

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::int_eval::limits;

/// A folded constant: its type and its value.
#[derive(Clone, Debug)]
pub(super) struct FoldedConst {
    /// The type the value has, [`HirType::Error`] for a [`Self::poison`].
    pub(super) ty: HirType,
    /// The value, held in the widest form of its kind: an `i128`, an `f64`.
    pub(super) value: HirConstValue,
}

impl FoldedConst {
    /// The stand-in for a constant that could not be folded, after its failure
    /// was reported. Operators answer it with itself and report nothing, so one
    /// mistake is one diagnostic.
    pub(super) fn poison() -> Self {
        Self {
            ty: HirType::Error,
            value: HirConstValue::Int(0),
        }
    }

    /// Whether this stands for a failure already reported.
    pub(super) fn is_poison(&self) -> bool {
        self.ty == HirType::Error
    }

    /// A float of type `ty`, rounded to the precision `ty` holds: an `f32`
    /// constant is the `f32` nearest `value`, as the run-time operation that
    /// replaces it would produce, not the `f64` it was computed in.
    pub(super) fn float(ty: HirType, value: f64) -> Self {
        let value = match ty {
            HirType::F32 => f64::from(value as f32),
            _ => value,
        };
        Self {
            ty,
            value: HirConstValue::Float(value),
        }
    }

    /// The result of a comparison or a logical operator.
    pub(super) fn boolean(value: bool) -> Self {
        Self {
            ty: HirType::Bool,
            value: HirConstValue::Bool(value),
        }
    }

    /// `value` as a constant of the integer type `ty`, or — when `ty` cannot
    /// hold it — one diagnostic naming the mathematical result, and the poison.
    pub(super) fn int_in_range(ctx: &mut LowerCtx, ty: HirType, value: i128, span: Span) -> Self {
        if !limits::fits(value, &ty) {
            let type_name = ctx.pretty_type(&ty);
            ctx.err(SemanticError::const_int_overflow(value, &type_name, span));
            return Self::poison();
        }
        Self {
            ty,
            value: HirConstValue::Int(value),
        }
    }

    /// This constant as one of type `target`, by the rule a typed binding
    /// applies (`let x : target = <this>`): `None` when that rule refuses.
    ///
    /// The rule is [`AssignContext::VariableInit`], asked of the same function
    /// a local binding asks, so what a `const` accepts and what a `let` accepts
    /// cannot come apart. Only numbers are carried: a slot that would absorb a
    /// value into a wrapper (`i32 | null`) has no constant form here.
    pub(super) fn carried_into(&self, ctx: &LowerCtx, target: &HirType) -> Option<Self> {
        if self.ty == *target {
            return Some(self.clone());
        }
        let both_numbers = self.ty.is_numeric() && target.is_numeric();
        if !both_numbers || !ctx.is_assignable_in(&self.ty, target, AssignContext::VariableInit) {
            return None;
        }
        Some(self.converted_to(target))
    }

    /// The same number as a value of the numeric type `target`: an integer
    /// becomes the float nearest it when `target` is one, every other pair
    /// keeps its value.
    pub(super) fn converted_to(&self, target: &HirType) -> Self {
        if let HirConstValue::Int(integer) = self.value {
            if target.is_float() {
                return Self::float(target.clone(), integer as f64);
            }
        }
        Self {
            ty: target.clone(),
            value: self.value.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    fn span() -> Span {
        Span::new(0, 1)
    }

    /// An `f32` constant holds the `f32` nearest its value.
    #[test]
    fn test_float_of_type_f32_rounds_to_single_precision() {
        let folded = FoldedConst::float(HirType::F32, 16_777_217.0);
        assert!(matches!(folded.value, HirConstValue::Float(f) if f == 16_777_216.0));
        let double = FoldedConst::float(HirType::F64, 16_777_217.0);
        assert!(matches!(double.value, HirConstValue::Float(f) if f == 16_777_217.0));
    }

    /// A value its type cannot hold is one diagnostic and the poison, never a
    /// live value the next operator would report again.
    #[test]
    fn test_int_in_range_overflow_is_one_diagnostic_and_poison() {
        let mut ctx = LowerCtx::new();
        let folded = FoldedConst::int_in_range(&mut ctx, HirType::I8, 200, span());
        assert!(folded.is_poison());
        assert_eq!(ctx.errors.len(), 1, "{:#?}", ctx.errors);
        assert_eq!(ctx.errors[0].code, ErrorCode::E0001);
    }

    /// The language's binding rule decides what a constant carries: `u32`
    /// reaches the wider `i64` (every value fits) but `u64` does not (some do
    /// not), and `i32` reaches `f64` as the float nearest it.
    #[test]
    fn test_carried_into_follows_the_binding_rule() {
        let ctx = LowerCtx::new();
        let unsigned = FoldedConst {
            ty: HirType::U32,
            value: HirConstValue::Int(5),
        };
        assert!(unsigned.carried_into(&ctx, &HirType::I64).is_some());
        assert!(unsigned.carried_into(&ctx, &HirType::U64).is_some());
        let wide_unsigned = FoldedConst {
            ty: HirType::U64,
            value: HirConstValue::Int(5),
        };
        assert!(wide_unsigned.carried_into(&ctx, &HirType::I64).is_none());
        let signed = FoldedConst {
            ty: HirType::I32,
            value: HirConstValue::Int(3),
        };
        let widened = signed.carried_into(&ctx, &HirType::F64);
        assert!(matches!(
            widened,
            Some(FoldedConst {
                ty: HirType::F64,
                value: HirConstValue::Float(f),
            }) if f == 3.0
        ));
    }
}
