//! Global constant-initialiser evaluation for the id-preregistration pass.
//!
//! Pipeline role: a top-level `const` / `let`, or a class `static`, must fold
//! to a [`axle_hir::HirConstValue`] here (pass 1 reserves ids before any body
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

use axle_ast::declaration::VariableDecl;
use axle_ast::{AxleType, BinaryOp, Expression, ExpressionKind, UnaryOp};
use axle_diagnostics::Span;
use axle_hir::HirType;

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
mod tests {
    use axle_ast::{Mutability, NodeId};
    use axle_hir::HirConstValue;

    use super::*;
    use crate::error::ErrorCode;

    fn span() -> Span {
        Span::new(0, 1)
    }

    fn int_lit(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), span(), NodeId::new(0))
    }

    fn float_lit(v: f64) -> Expression {
        Expression::new(ExpressionKind::FloatLiteral(v), span(), NodeId::new(0))
    }

    fn bool_lit(b: bool) -> Expression {
        Expression::new(ExpressionKind::BoolLiteral(b), span(), NodeId::new(0))
    }

    /// A bare integer literal with no declared type infers `i32`.
    #[test]
    fn test_eval_const_expr_int_no_decl_infers_i32() {
        let mut ctx = LowerCtx::new();
        let FoldedConst { ty, value: val } = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            None,
            &int_lit(7),
        );
        assert_eq!(ty, HirType::I32);
        assert!(matches!(val, HirConstValue::Int(7)));
        assert!(ctx.errors.is_empty(), "well-typed literal must not error");
    }

    /// An integer literal declared `f64` coerces to a float constant.
    #[test]
    fn test_eval_const_expr_int_to_declared_float_coerces() {
        let mut ctx = LowerCtx::new();
        let FoldedConst { ty, value: val } = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::F64),
            &int_lit(3),
        );
        assert_eq!(ty, HirType::F64);
        assert!(matches!(val, HirConstValue::Float(f) if (f - 3.0).abs() < f64::EPSILON));
        assert!(ctx.errors.is_empty());
    }

    /// `-5` negates an integer literal in place.
    #[test]
    fn test_eval_const_expr_negation_negates_int() {
        let mut ctx = LowerCtx::new();
        let neg = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(int_lit(5)),
            },
            span(),
            NodeId::new(0),
        );
        let FoldedConst { ty, value: val } =
            eval_const_expr(&mut ctx, &mut GlobalConstants::default(), "g", None, &neg);
        assert_eq!(ty, HirType::I32);
        assert!(matches!(val, HirConstValue::Int(-5)));
    }

    /// An integer global whose value overflows its declared sized-int
    /// width raises E0001, matching the local `let x : i8 = 1000;` path.
    #[test]
    fn test_eval_const_expr_int_overflows_declared_i8_errors() {
        let mut ctx = LowerCtx::new();
        let folded = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::I8),
            &int_lit(1000),
        );
        assert!(folded.is_poison(), "a refused value is not carried on");
        assert_eq!(ctx.errors.len(), 1, "{:#?}", ctx.errors);
        assert_eq!(ctx.errors[0].code, ErrorCode::E0001);
    }

    /// `i8 g = -128;` (AST `Neg(IntLiteral(128))`) is in range: the check
    /// runs on the folded -128, not the operand 128, so it must not error.
    #[test]
    fn test_eval_const_expr_negative_min_i8_is_in_range() {
        let mut ctx = LowerCtx::new();
        let neg = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(int_lit(128)),
            },
            span(),
            NodeId::new(0),
        );
        let FoldedConst { ty, value: val } = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::I8),
            &neg,
        );
        assert_eq!(ty, HirType::I8);
        assert!(matches!(val, HirConstValue::Int(-128)));
        assert!(
            ctx.errors.is_empty(),
            "i8 g = -128 is in range and must not error; got {:#?}",
            ctx.errors
        );
    }

    fn negate(operand: Expression) -> Expression {
        Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(operand),
            },
            span(),
            NodeId::new(0),
        )
    }

    /// `i8 g = -(-128);` is 128: the double negation meets the width check the
    /// single one does.
    #[test]
    fn test_eval_const_expr_double_negation_of_i8_min_overflows() {
        let mut ctx = LowerCtx::new();
        let double = negate(negate(int_lit(128)));
        let _ = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::I8),
            &double,
        );
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "i8 g = -(-128) must overflow; got {:#?}",
            ctx.errors
        );
    }

    /// The negation of an in-range nested value stays in range for every
    /// sized integer's maximum, and one past it overflows.
    #[test]
    fn test_eval_const_expr_double_negation_boundaries_per_width() {
        for (declared, max) in [
            (HirType::I8, 127_i128),
            (HirType::I16, 32_767),
            (HirType::I32, 2_147_483_647),
            (HirType::I64, 9_223_372_036_854_775_807),
        ] {
            let mut ctx = LowerCtx::new();
            let _ = eval_const_expr(
                &mut ctx,
                &mut GlobalConstants::default(),
                "g",
                Some(&declared),
                &negate(negate(int_lit(max))),
            );
            assert!(ctx.errors.is_empty(), "{declared:?}: -(-max) is max");
            let mut ctx = LowerCtx::new();
            let _ = eval_const_expr(
                &mut ctx,
                &mut GlobalConstants::default(),
                "g",
                Some(&declared),
                &negate(negate(int_lit(max + 1))),
            );
            assert!(
                ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
                "{declared:?}: -(-(max+1)) is max+1 and must overflow"
            );
        }
    }

    /// A triple negation of an unsigned literal is a negative value and
    /// overflows every unsigned width.
    #[test]
    fn test_eval_const_expr_negated_unsigned_nested_overflows() {
        let mut ctx = LowerCtx::new();
        let triple = negate(negate(negate(int_lit(1))));
        let _ = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::U8),
            &triple,
        );
        assert!(ctx.errors.iter().any(|e| e.code == ErrorCode::E0001));
    }

    /// An in-range integer global emits no diagnostic.
    #[test]
    fn test_eval_const_expr_int_in_range_i8_is_silent() {
        let mut ctx = LowerCtx::new();
        let _ = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::I8),
            &int_lit(100),
        );
        assert!(ctx.errors.is_empty(), "in-range i8 := 100 must not error");
    }

    /// A `bool` literal against a declared `i32` is one type mismatch (E0001
    /// `global_type_mismatch`) and a poison, not a live `i32`.
    #[test]
    fn test_eval_const_expr_bool_vs_declared_int_mismatch() {
        let mut ctx = LowerCtx::new();
        let folded = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::I32),
            &bool_lit(true),
        );
        assert!(folded.is_poison());
        assert_eq!(ctx.errors.len(), 1, "{:#?}", ctx.errors);
        assert_eq!(ctx.errors[0].code, ErrorCode::E0001);
    }

    /// A `float` literal against a declared `i32` is likewise a mismatch.
    #[test]
    fn test_eval_const_expr_float_vs_declared_int_mismatch() {
        let mut ctx = LowerCtx::new();
        let before = ctx.errors.len();
        let _ = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::I32),
            &float_lit(1.5),
        );
        assert!(
            ctx.errors.len() > before,
            "float initialiser for an i32 global must record a diagnostic"
        );
    }

    fn string_lit(s: &str) -> Expression {
        Expression::new(
            ExpressionKind::StringLiteral(s.to_string()),
            span(),
            NodeId::new(0),
        )
    }

    fn char_lit(c: char) -> Expression {
        Expression::new(ExpressionKind::CharLiteral(c), span(), NodeId::new(0))
    }

    /// A string literal with no declared type infers `string`, and the
    /// exact interned string content round-trips (compared against a
    /// fresh intern of the same text — `intern_string` dedups, so an
    /// equal `StringId` proves the same text was interned).
    #[test]
    fn test_eval_const_expr_string_no_decl_infers_string() {
        let mut ctx = LowerCtx::new();
        let FoldedConst { ty, value: val } = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            None,
            &string_lit("axle"),
        );
        assert_eq!(ty, HirType::String);
        let HirConstValue::Str(id) = val else {
            panic!("expected HirConstValue::Str, got {val:?}");
        };
        assert_eq!(id, ctx.intern_string("axle".to_string()));
        assert!(ctx.errors.is_empty());
    }

    /// A `char` literal with no declared type infers `char`.
    #[test]
    fn test_eval_const_expr_char_no_decl_infers_char() {
        let mut ctx = LowerCtx::new();
        let FoldedConst { ty, value: val } = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            None,
            &char_lit('z'),
        );
        assert_eq!(ty, HirType::Char);
        assert!(matches!(val, HirConstValue::Char('z')));
        assert!(ctx.errors.is_empty());
    }

    /// A `string` literal against a declared `i32` global is a type mismatch,
    /// whatever the literal's kind.
    #[test]
    fn test_eval_const_expr_string_vs_declared_int_mismatch() {
        let mut ctx = LowerCtx::new();
        let folded = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::I32),
            &string_lit("nope"),
        );
        assert!(folded.is_poison());
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "string initialiser for an i32 global must surface a type-mismatch; got {:#?}",
            ctx.errors
        );
    }

    /// An initializer naming something that is no constant records E0720, not
    /// a silent fallback.
    #[test]
    fn test_eval_const_expr_non_literal_initializer_errors() {
        let mut ctx = LowerCtx::new();
        let ident = Expression::new(
            ExpressionKind::Identifier("other_global".into()),
            span(),
            NodeId::new(0),
        );
        let _ = eval_const_expr(&mut ctx, &mut GlobalConstants::default(), "g", None, &ident);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0720),
            "a non-constant initializer must surface E0720, got {:#?}",
            ctx.errors
        );
    }

    /// `-1.5` negates a folded float literal — the `HirConstValue::Float(f)` arm of
    /// the negation match, distinct from the `HirConstValue::Int` arm already
    /// covered by [`test_eval_const_expr_negation_negates_int`].
    #[test]
    fn test_eval_const_expr_negation_negates_float() {
        let mut ctx = LowerCtx::new();
        let neg = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(float_lit(1.5)),
            },
            span(),
            NodeId::new(0),
        );
        let FoldedConst { ty, value: val } =
            eval_const_expr(&mut ctx, &mut GlobalConstants::default(), "g", None, &neg);
        assert_eq!(ty, HirType::F64);
        assert!(matches!(val, HirConstValue::Float(f) if (f + 1.5).abs() < f64::EPSILON));
        assert!(ctx.errors.is_empty());
    }

    /// Negating a non-numeric constant (`-true`, AST-legal but semantically
    /// empty) is refused with `global_requires_const_initializer` rather than
    /// passing the un-negated value through.
    #[test]
    fn test_eval_const_expr_negation_of_bool_errors() {
        let mut ctx = LowerCtx::new();
        let neg = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(bool_lit(true)),
            },
            span(),
            NodeId::new(0),
        );
        let _ = eval_const_expr(&mut ctx, &mut GlobalConstants::default(), "g", None, &neg);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0720),
            "negating a non-numeric constant must surface E0720, got {:#?}",
            ctx.errors
        );
    }

    /// `i64::MAX` fits an `i64` global: the range check is the type's own
    /// window, not the narrowest width's.
    #[test]
    fn test_eval_const_expr_i64_max_fits_declared_i64() {
        let mut ctx = LowerCtx::new();
        let FoldedConst { ty, .. } = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::I64),
            &int_lit(i128::from(i64::MAX)),
        );
        assert_eq!(ty, HirType::I64);
        assert!(ctx.errors.is_empty(), "i64::MAX must fit an i64 global");
    }

    /// Every unsigned width accepts its own maximum as a global, and the
    /// placeholder keeps the declared type.
    #[test]
    fn test_eval_const_expr_unsigned_maximum_is_accepted() {
        let cases = [
            (HirType::U8, 255_i128),
            (HirType::U16, 65_535),
            (HirType::U32, 4_294_967_295),
            (HirType::U64, 18_446_744_073_709_551_615),
        ];
        for (declared, max) in cases {
            let mut ctx = LowerCtx::new();
            let FoldedConst { ty, value: val } = eval_const_expr(
                &mut ctx,
                &mut GlobalConstants::default(),
                "g",
                Some(&declared),
                &int_lit(max),
            );
            assert_eq!(ty, declared);
            assert!(matches!(val, HirConstValue::Int(v) if v == max));
            assert!(
                ctx.errors.is_empty(),
                "{declared:?} maximum must fit; got {:#?}",
                ctx.errors
            );
        }
    }

    /// One past an unsigned maximum, and a negated literal, overflow with
    /// E0001, not a type mismatch: the declared type is an integer.
    #[test]
    fn test_eval_const_expr_unsigned_overflow_and_negative_error() {
        let mut ctx = LowerCtx::new();
        let _ = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::U8),
            &int_lit(256),
        );
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "u8 g = 256 must overflow; got {:#?}",
            ctx.errors
        );
        let mut ctx = LowerCtx::new();
        let neg = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(int_lit(1)),
            },
            span(),
            NodeId::new(0),
        );
        let _ = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::U32),
            &neg,
        );
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "u32 g = -1 must overflow; got {:#?}",
            ctx.errors
        );
    }

    /// An integer literal against a declared `bool` is a mismatch: no
    /// integer type reaches the literal, and the slot takes no integer.
    #[test]
    fn test_eval_const_expr_int_vs_declared_bool_mismatch() {
        let mut ctx = LowerCtx::new();
        let folded = eval_const_expr(
            &mut ctx,
            &mut GlobalConstants::default(),
            "g",
            Some(&HirType::Bool),
            &int_lit(1),
        );
        assert!(folded.is_poison());
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "an integer literal against a declared bool must mismatch; got {:#?}",
            ctx.errors
        );
    }

    fn var_decl(
        name: &str,
        var_type: Option<axle_ast::AxleType>,
        initializer: Option<Expression>,
    ) -> VariableDecl {
        VariableDecl {
            name: name.to_string(),
            var_type,
            initializer,
            mutability: Mutability::Immutable,
            span: span(),
        }
    }

    /// A global with NO initializer (`const G : i32;`) is one E0720 and a
    /// poison, whatever type it declares, so a constant reading it stays
    /// silent.
    #[test]
    fn test_eval_global_const_missing_initializer_errors() {
        let mut ctx = LowerCtx::new();
        let v = var_decl("G", Some(AxleType::I32), None);
        let folded = eval_global_const(&mut ctx, &mut GlobalConstants::default(), &v, span());
        assert!(folded.is_poison());
        assert_eq!(ctx.errors.len(), 1, "{:#?}", ctx.errors);
        assert_eq!(ctx.errors[0].code, ErrorCode::E0720);
    }

    /// `eval_global_const` with an explicit declared type resolves it
    /// (via `types::resolve_type_silent`) and checks the initializer
    /// against it — the full wrapper, not just the inner `eval_const_expr`
    /// tested everywhere else in this module.
    #[test]
    fn test_eval_global_const_with_declared_type_checks_initializer() {
        let mut ctx = LowerCtx::new();
        let v = var_decl("G", Some(AxleType::I8), Some(int_lit(1000)));
        let folded = eval_global_const(&mut ctx, &mut GlobalConstants::default(), &v, span());
        assert!(folded.is_poison());
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "i8 G = 1000 must overflow through the eval_global_const wrapper too"
        );
    }

    /// `eval_global_const` with an `Inferred` declared type (no `: T`
    /// annotation) infers the type from the initializer, same as passing
    /// `None` to `eval_const_expr` directly.
    #[test]
    fn test_eval_global_const_inferred_type_infers_from_initializer() {
        let mut ctx = LowerCtx::new();
        let v = var_decl("G", None, Some(int_lit(42)));
        let FoldedConst { ty, value: val } =
            eval_global_const(&mut ctx, &mut GlobalConstants::default(), &v, span());
        assert_eq!(ty, HirType::I32);
        assert!(matches!(val, HirConstValue::Int(42)));
        assert!(ctx.errors.is_empty());
    }
}
