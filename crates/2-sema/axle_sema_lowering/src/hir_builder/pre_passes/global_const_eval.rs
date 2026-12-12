//! Global constant-initialiser evaluation for the id-preregistration pass.
//!
//! Pipeline role: a top-level `const` / `let`, or a class `static`, must fold
//! to a [`axle_hir::program::HirConstValue`] here (pass 1 reserves ids before any body
//! lowers), so a global that overflows its type (`const G : i8 = 1000;`) fails
//! at compile time with the E0001 the local `let x : i8 = 1000;` raises, instead
//! of truncating in codegen.
//!
//! Entry: a declaration's AST initialiser and its optional resolved slot type.
//! Exit: a [`FoldedConst`] of the slot type, or poison after exactly one
//! diagnostic.
//!
//! The grammar is the one a constant has: a literal (`global_const_literals`),
//! an operator over constants (`global_const_fold`), or the name of another
//! constant (`global_constants`), declared above or below. A call is not a
//! constant — nothing runs while pass 1 registers ids — and is refused as E0720.
//!
//! # Typing follows a local binding
//!
//! Every type decision is the one a local binding makes. The slot reaches only
//! an expression made of literals, a literal beside an unsigned operand takes
//! its type, two typed operands meet at the language's join, and the finished
//! value is carried into the slot by the rule `let x : slot = value` applies:
//! `A / B` over two `i32` constants divides as integers and the quotient is
//! widened into an `f64` slot afterwards, exactly as `let x : f64 = a / b`
//! does. A value the slot does not take is a mismatch (E0001).
//!
//! A failed read, a refused operator or a mismatched pair yields
//! [`FoldedConst::poison`], so the constants above it fold silently and the
//! mistake is reported once.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::VariableDecl;
use axle_ast::expression::{BinaryOp, Expression, ExpressionKind, UnaryOp};
use axle_ast::types::AxleType;

use super::folded_const::FoldedConst;
use super::global_const_fold as fold;
use super::global_const_literals::{
    fold_bool_literal, fold_char_literal, fold_float_literal, fold_int_literal,
    fold_string_literal, LiteralKind,
};
use super::global_const_operands::OperatorSite;
use super::global_constants::GlobalConstants;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types;

/// Evaluate a top-level global's initialiser to a constant of its declared
/// type, or of the type it folds to when none is declared.
///
/// `span` is the declaration's, for the errors that concern the declaration
/// itself; an error in the initialiser points at the sub-expression it
/// concerns. A missing initialiser is one diagnostic and the poison.
///
/// The declared type is resolved silently: pass 1 only reserves ids, so no lazy
/// synthesis and no E0014 happens here, and a global typed by a not-yet-reserved
/// user class must not fail on source order. Globals are primitive-only, so the
/// silent resolver returns the right type and a real mismatch surfaces in
/// [`settle`].
pub(super) fn eval_global_const(
    ctx: &mut LowerCtx,
    constants: &mut GlobalConstants,
    variable: &VariableDecl,
    span: Span,
) -> FoldedConst {
    let declared = match &variable.var_type {
        Some(AxleType::Inferred) | None => None,
        Some(declared) => Some(types::resolve_type_silent(ctx, declared, span)),
    };
    let Some(initializer) = &variable.initializer else {
        ctx.err(SemanticError::global_requires_const_initializer(
            &variable.name,
            span,
        ));
        return FoldedConst::poison();
    };
    eval_const_expr(
        ctx,
        constants,
        &variable.name,
        declared.as_ref(),
        initializer,
    )
}

/// The constant a `static` class field is initialised to.
///
/// The sibling of [`eval_global_const`], and the same evaluator underneath: a
/// class-level slot is a global whose key happens to be qualified, so its
/// initialiser obeys the one constant grammar rather than a second one that
/// could drift from it.
///
/// An initialiser is required. A class-level slot with no value has no defined
/// content — unlike an instance field, nothing constructs it per object, so
/// there is no later moment at which it could be given one.
pub(super) fn eval_static_field_const(
    ctx: &mut LowerCtx,
    constants: &mut GlobalConstants,
    key: &str,
    declared: &AxleType,
    init: Option<&Expression>,
    span: Span,
) -> FoldedConst {
    let declared = types::resolve_type_silent(ctx, declared, span);
    let Some(init) = init else {
        ctx.err(SemanticError::global_requires_const_initializer(key, span));
        return FoldedConst::poison();
    };
    eval_const_expr(ctx, constants, key, Some(&declared), init)
}

/// Fold `expr` and carry the result into the declared slot, when there is one.
fn eval_const_expr(
    ctx: &mut LowerCtx,
    constants: &mut GlobalConstants,
    name: &str,
    declared: Option<&HirType>,
    expr: &Expression,
) -> FoldedConst {
    let mut folder = ConstFolder {
        ctx,
        constants,
        name,
    };
    let folded = folder.expr(declared, expr);
    settle(folder.ctx, name, declared, folded, expr.span)
}

/// `folded` as a constant of the slot's type, by the rule a typed binding
/// applies; a mismatch (`const X : i32 = 1 < 2;`) otherwise. A value already
/// reported is left alone.
fn settle(
    ctx: &mut LowerCtx,
    name: &str,
    declared: Option<&HirType>,
    folded: FoldedConst,
    span: Span,
) -> FoldedConst {
    let Some(slot) = declared else {
        return folded;
    };
    if folded.is_poison() || *slot == HirType::Error {
        return folded;
    }
    match folded.carried_into(ctx, slot) {
        Some(carried) => carried,
        None => {
            let expected = ctx.pretty_type(slot);
            let found = ctx.pretty_type(&folded.ty);
            ctx.err(SemanticError::global_type_mismatch(
                name, &expected, &found, span,
            ));
            FoldedConst::poison()
        }
    }
}

/// One fold in progress: the lowering context, the unit's constants, and the
/// constant being declared, which every diagnostic names.
struct ConstFolder<'run, 'unit> {
    ctx: &'run mut LowerCtx,
    constants: &'run mut GlobalConstants<'unit>,
    name: &'run str,
}

impl ConstFolder<'_, '_> {
    /// Fold one expression. `slot` is the declared type on offer; it reaches
    /// the expression only when the expression is made of literals, and a named
    /// constant never takes it.
    fn expr(&mut self, slot: Option<&HirType>, expr: &Expression) -> FoldedConst {
        let hint = LiteralKind::slot_hint(expr, slot);
        let span = expr.span;
        match &expr.kind {
            ExpressionKind::IntLiteral(value) => fold_int_literal(self.ctx, hint, *value, span),
            ExpressionKind::FloatLiteral(value) => fold_float_literal(hint, *value),
            ExpressionKind::BoolLiteral(value) => fold_bool_literal(*value),
            ExpressionKind::CharLiteral(value) => fold_char_literal(*value),
            ExpressionKind::StringLiteral(text) => fold_string_literal(self.ctx, text),
            ExpressionKind::Unary { op, operand } => self.unary(hint, op, operand, span),
            ExpressionKind::Binary { left, op, right } => self.binary(hint, left, op, right, span),
            ExpressionKind::Identifier(constant) => {
                self.constants.read(self.ctx, self.name, constant, span)
            }
            _ => self.refuse_initialiser(span),
        }
    }

    fn unary(
        &mut self,
        hint: Option<&HirType>,
        op: &UnaryOp,
        operand: &Expression,
        span: Span,
    ) -> FoldedConst {
        match op {
            UnaryOp::Negate => self.negation(hint, operand, span),
            UnaryOp::LogicalNot => {
                let operand = self.expr(None, operand);
                fold::logical_not(self.ctx, self.name, operand, span)
            }
            UnaryOp::BitNot => {
                let operand = self.expr(hint, operand);
                fold::bit_not(self.ctx, self.name, operand, span)
            }
        }
    }

    /// Fold `-operand`.
    ///
    /// `-<int literal>` is folded to the negated value *before* the width
    /// check: the AST shape of `-128` is `Neg(IntLiteral(128))`, and `128` does
    /// not fit an `i8` where the final `-128` does. A literal is non-negative,
    /// so negating it never overflows the `i128` it is held in. Any other
    /// operand folds first and the negation is range-checked as the result:
    /// `-(-128)` is `128`, outside `i8`.
    fn negation(
        &mut self,
        hint: Option<&HirType>,
        operand: &Expression,
        span: Span,
    ) -> FoldedConst {
        if let ExpressionKind::IntLiteral(value) = &operand.kind {
            return fold_int_literal(self.ctx, hint, -*value, span);
        }
        let operand = self.expr(hint, operand);
        fold::negate(self.ctx, self.name, operand, span)
    }

    fn binary(
        &mut self,
        hint: Option<&HirType>,
        left: &Expression,
        op: &BinaryOp,
        right: &Expression,
        span: Span,
    ) -> FoldedConst {
        let (lhs, rhs) = if op.is_shift() {
            self.shift_operands(hint, left, right)
        } else {
            self.value_operands(hint, left, right)
        };
        let site = OperatorSite {
            name: self.name,
            op,
            span,
        };
        fold::binary(self.ctx, site, lhs, rhs)
    }

    /// A shift's count is typed by nothing but itself: the slot types what is
    /// shifted, never by how much.
    fn shift_operands(
        &mut self,
        hint: Option<&HirType>,
        shifted: &Expression,
        count: &Expression,
    ) -> (FoldedConst, FoldedConst) {
        let lhs = self.expr(hint, shifted);
        let rhs = self.expr(None, count);
        (lhs, rhs)
    }

    /// Both sides of an operator that joins its operands. An operand made of
    /// literals is typed from the one beside it, so the typed one folds first.
    fn value_operands(
        &mut self,
        hint: Option<&HirType>,
        left: &Expression,
        right: &Expression,
    ) -> (FoldedConst, FoldedConst) {
        let left_is_literal = LiteralKind::of(left).is_some();
        let right_is_literal = LiteralKind::of(right).is_some();
        if left_is_literal && !right_is_literal {
            return self.fold_right_first(hint, left, right);
        }
        self.fold_left_first(hint, left, right)
    }

    fn fold_left_first(
        &mut self,
        hint: Option<&HirType>,
        left: &Expression,
        right: &Expression,
    ) -> (FoldedConst, FoldedConst) {
        let lhs = self.expr(hint, left);
        let right_hint = LiteralKind::hint_beside(right, &lhs.ty, hint);
        let rhs = self.expr(right_hint, right);
        (lhs, rhs)
    }

    fn fold_right_first(
        &mut self,
        hint: Option<&HirType>,
        left: &Expression,
        right: &Expression,
    ) -> (FoldedConst, FoldedConst) {
        let rhs = self.expr(hint, right);
        let left_hint = LiteralKind::hint_beside(left, &rhs.ty, hint);
        let lhs = self.expr(left_hint, left);
        (lhs, rhs)
    }

    /// An expression the constant grammar has no form for: a call, an index, a
    /// block.
    fn refuse_initialiser(&mut self, span: Span) -> FoldedConst {
        self.ctx
            .err(SemanticError::global_requires_const_initializer(
                self.name, span,
            ));
        FoldedConst::poison()
    }
}

#[cfg(test)]
#[path = "global_const_eval_tests.rs"]
mod tests;
