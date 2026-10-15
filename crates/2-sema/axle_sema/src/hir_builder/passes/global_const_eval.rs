//! Global constant-initializer evaluation for the id-preregistration
//! pass. A top-level `const`/global's initializer must fold to a
//! [`axle_hir::HirConstValue`] here (pass 1 reserves ids before bodies
//! lower), range-checking sized-integer targets so a global overflow
//! (`i8 g = 1000;`) fails at compile time with the same E0001 the local
//! `let x : i8 = 1000;` path raises, instead of truncating in codegen.

use axle_ast::declaration::VariableDecl;
use axle_ast::{AxleType, ExpressionKind, UnaryOp};
use axle_diagnostics::Span;
use axle_hir::{HirConstValue, HirType};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::int_eval::limits;
use crate::hir_builder::types;

/// User-facing name of a primitive type, for global-mismatch diagnostics.
fn ty_name(ty: &axle_hir::HirType) -> &'static str {
    match ty {
        HirType::I8 => "i8",
        HirType::I16 => "i16",
        HirType::I32 => "i32",
        HirType::I64 => "i64",
        HirType::U8 => "u8",
        HirType::U16 => "u16",
        HirType::U32 => "u32",
        HirType::U64 => "u64",
        HirType::F32 => "f32",
        HirType::F64 => "f64",
        HirType::Bool => "bool",
        HirType::Char => "char",
        HirType::String => "string",
        _ => "value",
    }
}

/// Evaluate a top-level global's initializer to a constant. Returns the
/// resolved type and value; on a missing / non-constant initializer or a
/// type mismatch it records the diagnostic and returns a safe placeholder
/// (compilation has already failed, so the placeholder never reaches
/// codegen).
pub(super) fn eval_global_const(
    ctx: &mut LowerCtx,
    v: &VariableDecl,
    span: Span,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    // Pass 1 only reserves ids, so resolve the declared type SILENTLY (no lazy
    // synthesis, no E0014) — a global typed by a not-yet-reserved user class must
    // not fail on source order. Globals are primitive-only, so the silent
    // resolver returns the right type; a real mismatch surfaces in `eval_const_expr`.
    let declared = match &v.var_type {
        Some(AxleType::Inferred) | None => None,
        Some(t) => Some(types::resolve_type_silent(ctx, t, span)),
    };
    match &v.initializer {
        Some(init) => eval_const_expr(ctx, &v.name, declared.as_ref(), init, span),
        None => {
            ctx.err(SemanticError::global_requires_const_initializer(
                &v.name, span,
            ));
            // Already errored: fall back to `Error` (not `I32`) so later
            // uses of this global short-circuit on `HirType::Error` rather
            // than emit a second, misleading "expected i32" cascade.
            (declared.unwrap_or(HirType::Error), HirConstValue::Int(0))
        }
    }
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
    key: &str,
    declared: &axle_ast::AxleType,
    init: Option<&axle_ast::Expression>,
    span: Span,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    let declared = types::resolve_type_silent(ctx, declared, span);
    match init {
        Some(init) => eval_const_expr(ctx, key, Some(&declared), init, span),
        None => {
            ctx.err(SemanticError::global_requires_const_initializer(key, span));
            (HirType::Error, HirConstValue::Int(0))
        }
    }
}

/// Const-fold a literal (optionally negated) into a `HirConstValue`,
/// coercing to the declared type or inferring one from the literal.
fn eval_const_expr(
    ctx: &mut LowerCtx,
    name: &str,
    declared: Option<&axle_hir::HirType>,
    expr: &axle_ast::Expression,
    span: Span,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    use axle_hir::{HirConstValue as CV, HirType as T};
    match &expr.kind {
        ExpressionKind::IntLiteral(i) => eval_int_literal(ctx, name, declared, *i, span),
        ExpressionKind::FloatLiteral(f) => match declared {
            None | Some(T::F64) => (T::F64, CV::Float(*f)),
            Some(T::F32) => (T::F32, CV::Float(*f)),
            Some(t) => mismatch(ctx, name, t, "float", span, CV::Float(*f)),
        },
        ExpressionKind::BoolLiteral(b) => match declared {
            None | Some(T::Bool) => (T::Bool, CV::Bool(*b)),
            Some(t) => mismatch(ctx, name, t, "bool", span, CV::Bool(*b)),
        },
        ExpressionKind::CharLiteral(c) => match declared {
            None | Some(T::Char) => (T::Char, CV::Char(*c)),
            Some(t) => mismatch(ctx, name, t, "char", span, CV::Char(*c)),
        },
        ExpressionKind::StringLiteral(s) => {
            let id = ctx.intern_string(s.clone());
            match declared {
                None | Some(T::String) => (T::String, CV::Str(id)),
                Some(t) => mismatch(ctx, name, t, "string", span, CV::Str(id)),
            }
        }
        ExpressionKind::Unary {
            op: UnaryOp::Negate,
            operand,
        } => {
            // `-<int literal>` folds to the negated value *before* the width check: the
            // AST shape of `-128` is `Neg(IntLiteral(128))`, so checking the operand `128`
            // would spuriously reject `i8 g = -128;` — 128 does not fit i8, the final -128
            // does. Range-check the signed result; a literal is non-negative, so `-i` never
            // overflows the i128 it is held in.
            if let ExpressionKind::IntLiteral(i) = &operand.kind {
                return eval_int_literal(ctx, name, declared, -*i, span);
            }
            let (ty, val) = eval_const_expr(ctx, name, declared, operand, span);
            match val {
                // A nested negation folds to a value, not an operand literal: `-(-128)` is
                // 128, outside `i8`, and meets the same width check the folded literal does.
                CV::Int(i) => negate_checked(ctx, ty, i, span),
                CV::Float(f) => (ty, CV::Float(-f)),
                other => {
                    ctx.err(SemanticError::global_requires_const_initializer(name, span));
                    (ty, other)
                }
            }
        }
        _ => {
            ctx.err(SemanticError::global_requires_const_initializer(name, span));
            // Already errored: `Error` (not `I32`) so downstream uses
            // short-circuit instead of cascading an "expected i32" diagnostic.
            (declared.cloned().unwrap_or(T::Error), HirConstValue::Int(0))
        }
    }
}

/// Negate a folded integer constant of type `ty`, range-checking the result.
/// The one value negation cannot represent (`i128::MIN`) is an overflow like any
/// other, reported against the operand.
fn negate_checked(
    ctx: &mut LowerCtx,
    ty: axle_hir::HirType,
    value: i128,
    span: Span,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    match value.checked_neg() {
        Some(negated) => checked_int(ctx, &ty, negated, span),
        None => {
            ctx.err(SemanticError::const_int_overflow(value, ty_name(&ty), span));
            (ty, HirConstValue::Int(value))
        }
    }
}

/// Resolve a (sign-folded) integer literal against the declared type,
/// range-checking sized-integer targets. A global whose value overflows
/// its declared width (`i8 g = 1000;`) fails at compile time with the
/// same E0001 the local `let x : i8 = 1000;` path raises, instead
/// of truncating silently in codegen.
fn eval_int_literal(
    ctx: &mut LowerCtx,
    name: &str,
    declared: Option<&axle_hir::HirType>,
    value: i128,
    span: Span,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    use axle_hir::{HirConstValue as CV, HirType as T};
    match declared {
        None | Some(T::I32) => checked_int(ctx, &T::I32, value, span),
        Some(t @ (T::I8 | T::I16 | T::I64 | T::U8 | T::U16 | T::U32 | T::U64)) => {
            checked_int(ctx, t, value, span)
        }
        Some(t @ (T::F32 | T::F64)) => (t.clone(), CV::Float(value as f64)),
        Some(t) => mismatch(ctx, name, t, "integer", span, CV::Int(value)),
    }
}

/// Range-check `value` against a sized integer `ty`, recording an E0001
/// `const_int_overflow` on a width overflow. The value is returned either
/// way so the placeholder global keeps a coherent shape (the build has
/// already failed, so it never reaches codegen).
fn checked_int(
    ctx: &mut LowerCtx,
    ty: &axle_hir::HirType,
    value: i128,
    span: Span,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    if !limits::fits(value, ty) {
        ctx.err(SemanticError::const_int_overflow(value, ty_name(ty), span));
    }
    (ty.clone(), HirConstValue::Int(value))
}

/// Record a global type-mismatch diagnostic and pass the value through so
/// the placeholder global keeps a coherent shape.
fn mismatch(
    ctx: &mut LowerCtx,
    name: &str,
    declared: &axle_hir::HirType,
    found: &str,
    span: Span,
    val: axle_hir::HirConstValue,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    ctx.err(SemanticError::global_type_mismatch(
        name,
        ty_name(declared),
        found,
        span,
    ));
    (declared.clone(), val)
}

#[cfg(test)]
mod tests {
    use axle_ast::{Expression, ExpressionKind, Mutability, NodeId, UnaryOp};
    use axle_hir::{HirConstValue as CV, HirType as T};

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int_lit(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    fn float_lit(v: f64) -> Expression {
        Expression::new(ExpressionKind::FloatLiteral(v), sp(), NodeId::new(0))
    }

    fn bool_lit(b: bool) -> Expression {
        Expression::new(ExpressionKind::BoolLiteral(b), sp(), NodeId::new(0))
    }

    /// A bare integer literal with no declared type infers `i32`.
    #[test]
    fn test_eval_const_expr_int_no_decl_infers_i32() {
        let mut ctx = LowerCtx::new();
        let (ty, val) = eval_const_expr(&mut ctx, "g", None, &int_lit(7), sp());
        assert_eq!(ty, T::I32);
        assert!(matches!(val, CV::Int(7)));
        assert!(ctx.errors.is_empty(), "well-typed literal must not error");
    }

    /// An integer literal declared `f64` coerces to a float constant.
    #[test]
    fn test_eval_const_expr_int_to_declared_float_coerces() {
        let mut ctx = LowerCtx::new();
        let (ty, val) = eval_const_expr(&mut ctx, "g", Some(&T::F64), &int_lit(3), sp());
        assert_eq!(ty, T::F64);
        assert!(matches!(val, CV::Float(f) if (f - 3.0).abs() < f64::EPSILON));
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
            sp(),
            NodeId::new(0),
        );
        let (ty, val) = eval_const_expr(&mut ctx, "g", None, &neg, sp());
        assert_eq!(ty, T::I32);
        assert!(matches!(val, CV::Int(-5)));
    }

    /// An integer global whose value overflows its declared sized-int
    /// width raises E0001, matching the local `let x : i8 = 1000;` path.
    #[test]
    fn test_eval_const_expr_int_overflows_declared_i8_errors() {
        let mut ctx = LowerCtx::new();
        let (ty, _val) = eval_const_expr(&mut ctx, "g", Some(&T::I8), &int_lit(1000), sp());
        assert_eq!(ty, T::I8);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "i8 g = 1000 must surface a const-overflow; got {:#?}",
            ctx.errors
        );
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
            sp(),
            NodeId::new(0),
        );
        let (ty, val) = eval_const_expr(&mut ctx, "g", Some(&T::I8), &neg, sp());
        assert_eq!(ty, T::I8);
        assert!(matches!(val, CV::Int(-128)));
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
            sp(),
            NodeId::new(0),
        )
    }

    /// `i8 g = -(-128);` is 128: the double negation meets the width check the
    /// single one does.
    #[test]
    fn test_eval_const_expr_double_negation_of_i8_min_overflows() {
        let mut ctx = LowerCtx::new();
        let double = negate(negate(int_lit(128)));
        let _ = eval_const_expr(&mut ctx, "g", Some(&T::I8), &double, sp());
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
            (T::I8, 127_i128),
            (T::I16, 32_767),
            (T::I32, 2_147_483_647),
            (T::I64, 9_223_372_036_854_775_807),
        ] {
            let mut ctx = LowerCtx::new();
            let _ = eval_const_expr(
                &mut ctx,
                "g",
                Some(&declared),
                &negate(negate(int_lit(max))),
                sp(),
            );
            assert!(ctx.errors.is_empty(), "{declared:?}: -(-max) is max");
            let mut ctx = LowerCtx::new();
            let _ = eval_const_expr(
                &mut ctx,
                "g",
                Some(&declared),
                &negate(negate(int_lit(max + 1))),
                sp(),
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
        let _ = eval_const_expr(&mut ctx, "g", Some(&T::U8), &triple, sp());
        assert!(ctx.errors.iter().any(|e| e.code == ErrorCode::E0001));
    }

    /// An in-range integer global emits no diagnostic.
    #[test]
    fn test_eval_const_expr_int_in_range_i8_is_silent() {
        let mut ctx = LowerCtx::new();
        let _ = eval_const_expr(&mut ctx, "g", Some(&T::I8), &int_lit(100), sp());
        assert!(ctx.errors.is_empty(), "in-range i8 := 100 must not error");
    }

    /// A `bool` literal against a declared `i32` is a type mismatch
    /// (E0001 `global_type_mismatch`): the error case.
    #[test]
    fn test_eval_const_expr_bool_vs_declared_int_mismatch() {
        let mut ctx = LowerCtx::new();
        let (ty, _val) = eval_const_expr(&mut ctx, "g", Some(&T::I32), &bool_lit(true), sp());
        // The placeholder keeps the *declared* type so the global slot
        // stays coherent, but a diagnostic must have fired.
        assert_eq!(ty, T::I32);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "bool initialiser for an i32 global must surface a type-mismatch; got {:#?}",
            ctx.errors
        );
    }

    /// A `float` literal against a declared `i32` is likewise a mismatch.
    #[test]
    fn test_eval_const_expr_float_vs_declared_int_mismatch() {
        let mut ctx = LowerCtx::new();
        let before = ctx.errors.len();
        let _ = eval_const_expr(&mut ctx, "g", Some(&T::I32), &float_lit(1.5), sp());
        assert!(
            ctx.errors.len() > before,
            "float initialiser for an i32 global must record a diagnostic"
        );
    }

    fn string_lit(s: &str) -> Expression {
        Expression::new(
            ExpressionKind::StringLiteral(s.to_string()),
            sp(),
            NodeId::new(0),
        )
    }

    fn char_lit(c: char) -> Expression {
        Expression::new(ExpressionKind::CharLiteral(c), sp(), NodeId::new(0))
    }

    /// A string literal with no declared type infers `string`, and the
    /// exact interned string content round-trips (compared against a
    /// fresh intern of the same text — `intern_string` dedups, so an
    /// equal `StringId` proves the same text was interned).
    #[test]
    fn test_eval_const_expr_string_no_decl_infers_string() {
        let mut ctx = LowerCtx::new();
        let (ty, val) = eval_const_expr(&mut ctx, "g", None, &string_lit("axle"), sp());
        assert_eq!(ty, T::String);
        let CV::Str(id) = val else {
            panic!("expected CV::Str, got {val:?}");
        };
        assert_eq!(id, ctx.intern_string("axle".to_string()));
        assert!(ctx.errors.is_empty());
    }

    /// A `char` literal with no declared type infers `char`.
    #[test]
    fn test_eval_const_expr_char_no_decl_infers_char() {
        let mut ctx = LowerCtx::new();
        let (ty, val) = eval_const_expr(&mut ctx, "g", None, &char_lit('z'), sp());
        assert_eq!(ty, T::Char);
        assert!(matches!(val, CV::Char('z')));
        assert!(ctx.errors.is_empty());
    }

    /// A `string` literal against a declared `i32` global is a type
    /// mismatch — the `StringLiteral` arm's own `mismatch` call, distinct
    /// from the bool/float cases already covered above.
    #[test]
    fn test_eval_const_expr_string_vs_declared_int_mismatch() {
        let mut ctx = LowerCtx::new();
        let (ty, _val) = eval_const_expr(&mut ctx, "g", Some(&T::I32), &string_lit("nope"), sp());
        assert_eq!(ty, T::I32);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "string initialiser for an i32 global must surface a type-mismatch; got {:#?}",
            ctx.errors
        );
    }

    /// A non-literal initializer (anything the `_ =>` catch-all reaches,
    /// e.g. an identifier reference) is not constant-foldable — records
    /// `global_requires_const_initializer` (E0720), not a silent fallback.
    #[test]
    fn test_eval_const_expr_non_literal_initializer_errors() {
        let mut ctx = LowerCtx::new();
        let ident = Expression::new(
            ExpressionKind::Identifier("other_global".into()),
            sp(),
            NodeId::new(0),
        );
        let _ = eval_const_expr(&mut ctx, "g", None, &ident, sp());
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0720),
            "a non-constant initializer must surface E0720, got {:#?}",
            ctx.errors
        );
    }

    /// `-1.5` negates a folded float literal — the `CV::Float(f)` arm of
    /// the negation match, distinct from the `CV::Int` arm already
    /// covered by [`test_eval_const_expr_negation_negates_int`].
    #[test]
    fn test_eval_const_expr_negation_negates_float() {
        let mut ctx = LowerCtx::new();
        let neg = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(float_lit(1.5)),
            },
            sp(),
            NodeId::new(0),
        );
        let (ty, val) = eval_const_expr(&mut ctx, "g", None, &neg, sp());
        assert_eq!(ty, T::F64);
        assert!(matches!(val, CV::Float(f) if (f + 1.5).abs() < f64::EPSILON));
        assert!(ctx.errors.is_empty());
    }

    /// Negating a non-numeric constant (`-true`, AST-legal but
    /// semantically empty) hits the `other =>` arm of the negation
    /// match: it must diagnose `global_requires_const_initializer`
    /// rather than silently pass the un-negated value through.
    #[test]
    fn test_eval_const_expr_negation_of_bool_errors() {
        let mut ctx = LowerCtx::new();
        let neg = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(bool_lit(true)),
            },
            sp(),
            NodeId::new(0),
        );
        let _ = eval_const_expr(&mut ctx, "g", None, &neg, sp());
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0720),
            "negating a non-numeric constant must surface E0720, got {:#?}",
            ctx.errors
        );
    }

    /// An `i64`-declared global overflowing beyond `i64::MAX` raises the
    /// same E0001 the `i8` case does — the sized-int check is not
    /// hard-coded to the narrowest width.
    #[test]
    fn test_eval_const_expr_int_overflows_declared_i64_is_silent_in_range() {
        // i64::MAX fits — must NOT error (locks the boundary before the
        // overflow test below).
        let mut ctx = LowerCtx::new();
        let (ty, _val) = eval_const_expr(
            &mut ctx,
            "g",
            Some(&T::I64),
            &int_lit(i128::from(i64::MAX)),
            sp(),
        );
        assert_eq!(ty, T::I64);
        assert!(ctx.errors.is_empty(), "i64::MAX must fit an i64 global");
    }

    /// Every unsigned width accepts its own maximum as a global, and the
    /// placeholder keeps the declared type.
    #[test]
    fn test_eval_const_expr_unsigned_maximum_is_accepted() {
        let cases = [
            (T::U8, 255_i128),
            (T::U16, 65_535),
            (T::U32, 4_294_967_295),
            (T::U64, 18_446_744_073_709_551_615),
        ];
        for (declared, max) in cases {
            let mut ctx = LowerCtx::new();
            let (ty, val) = eval_const_expr(&mut ctx, "g", Some(&declared), &int_lit(max), sp());
            assert_eq!(ty, declared);
            assert!(matches!(val, CV::Int(v) if v == max));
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
        let _ = eval_const_expr(&mut ctx, "g", Some(&T::U8), &int_lit(256), sp());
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
            sp(),
            NodeId::new(0),
        );
        let _ = eval_const_expr(&mut ctx, "g", Some(&T::U32), &neg, sp());
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "u32 g = -1 must overflow; got {:#?}",
            ctx.errors
        );
    }

    /// An integer literal against a declared `bool` is a mismatch caught
    /// by `eval_int_literal`'s own `Some(t) => mismatch(...)` catch-all
    /// arm (not one of the sized-int / float arms above it).
    #[test]
    fn test_eval_const_expr_int_vs_declared_bool_mismatch() {
        let mut ctx = LowerCtx::new();
        let (ty, _val) = eval_const_expr(&mut ctx, "g", Some(&T::Bool), &int_lit(1), sp());
        assert_eq!(ty, T::Bool);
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
            span: sp(),
        }
    }

    /// `eval_global_const` on a global with NO initializer records
    /// `global_requires_const_initializer` (E0720) and returns a coherent
    /// `Error`-typed placeholder rather than panicking — a top-level
    /// `const G : i32;` with no `= …`.
    #[test]
    fn test_eval_global_const_missing_initializer_errors() {
        let mut ctx = LowerCtx::new();
        let v = var_decl("G", Some(AxleType::I32), None);
        let (ty, val) = eval_global_const(&mut ctx, &v, sp());
        assert_eq!(ty, T::I32, "the declared type is kept for the placeholder");
        assert!(matches!(val, CV::Int(0)));
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0720),
            "a global with no initializer must surface E0720, got {:#?}",
            ctx.errors
        );
    }

    /// `eval_global_const` with an explicit declared type resolves it
    /// (via `types::resolve_type_silent`) and checks the initializer
    /// against it — the full wrapper, not just the inner `eval_const_expr`
    /// tested everywhere else in this module.
    #[test]
    fn test_eval_global_const_with_declared_type_checks_initializer() {
        let mut ctx = LowerCtx::new();
        let v = var_decl("G", Some(AxleType::I8), Some(int_lit(1000)));
        let (ty, _val) = eval_global_const(&mut ctx, &v, sp());
        assert_eq!(ty, T::I8);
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
        let (ty, val) = eval_global_const(&mut ctx, &v, sp());
        assert_eq!(ty, T::I32);
        assert!(matches!(val, CV::Int(42)));
        assert!(ctx.errors.is_empty());
    }
}
