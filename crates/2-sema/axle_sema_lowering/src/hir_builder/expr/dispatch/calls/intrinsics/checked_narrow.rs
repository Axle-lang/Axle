//! `narrowChecked<T>(x)` — the narrowing that says "I know this fits", and traps
//! when it does not.
//!
//! `x as T` is the other one: it narrows whatever it is handed, and the
//! width it names is the answer for every operand. That is the right
//! default for a mask or a wrap, and the wrong one for the operation this
//! module exists for — lowering a type across a codebase because a value is
//! believed bounded. There, `as` states the belief and checks nothing, so a
//! belief that is wrong on one input path is a wrong value with no
//! diagnostic and no trace. The two spellings now say different things:
//! `as` truncates, `narrowChecked<T>` asserts.
//!
//! What it checks is the **target type's own range**, not the width: the
//! claim is "this is a `T`", so `narrowChecked<u8>(-1)` traps where `-1 as u8`
//! deliberately wraps to 255. That is the case a byte-oriented refactor
//! meets first, and the one a width-shaped rule would let through.
//!
//! Three verdicts, decided here:
//!
//! - the operand's proven range **always fits** — no check is emitted, and
//!   the node is a plain [`CastKind::IntTruncation`]. Asserting a fact the
//!   compiler already holds costs nothing at runtime.
//! - it **never fits** — a compile error, because a trap that always fires
//!   is a program that cannot run.
//! - otherwise — [`CastKind::CheckedIntNarrowing`], which codegen lowers to
//!   the compare and the trap.
//!
//! The name is reserved (E0003, `pre_passes::preregister_ids`): a call to
//! `narrowChecked` is always this, so a user function under that name could never
//! be reached.

use axle_diagnostics::Span;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_interval::Interval;

use axle_ast::expression::Expression as AstExpression;
use axle_ast::types::AxleType;
use axle_hir::expr::{HirCastExpr, HirExpr, HirExprKind};

use crate::error::msg::narrowing;
use crate::error::SemanticError;
use crate::hir_builder::bounds::infer::infer_range;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::types::resolve_type;

/// The reserved name. One spelling, so the reservation and the dispatch
/// cannot drift.
pub(crate) const NARROW_CHECKED: &str = "narrowChecked";

/// `true` for the name this module intercepts ahead of user resolution.
pub(crate) fn is_reserved_intrinsic_name(name: &str) -> bool {
    name == NARROW_CHECKED
}

/// Lower `narrowChecked<T>(x)`, or `None` when the call is not one.
///
/// Every refusal still lowers the operand (`walk_args_for_errors` on the
/// paths that do not) so a second mistake inside it is reported in the same
/// run rather than after the first is fixed.
pub(crate) fn try_checked_narrow(
    ctx: &mut LowerCtx,
    name: &str,
    generic_args: &[AxleType],
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    if name != NARROW_CHECKED {
        return None;
    }
    if generic_args.len() != 1 || args.len() != 1 {
        ctx.err(SemanticError::checked_narrow_shape(span));
        ctx.walk_args_for_errors(args);
        return Some(ctx.make_error(span, HirType::Error));
    }
    let to = resolve_type(ctx, &generic_args[0], span);
    let source = convert_expression(ctx, &args[0]);
    Some(checked_narrowing(ctx, source, to, span))
}

/// The checked narrowing of an already-lowered `source` to the integer type
/// `to`: what `narrowChecked<T>(x)` and `T::exact(x)` both build.
///
/// A pair the target cannot fail to hold is refused here, and the caller that
/// wants a plain conversion for it (`T::exact`) decides that before calling.
pub(crate) fn checked_narrowing(
    ctx: &mut LowerCtx,
    source: HirExpr,
    to: HirType,
    span: Span,
) -> HirExpr {
    // A side already diagnosed upstream carries the target forward rather
    // than a second complaint about a type nobody wrote.
    if matches!(to, HirType::Error)
        || matches!(source.kind, HirExprKind::Error)
        || matches!(source.ty, HirType::Error)
    {
        return ctx.make_error(span, to);
    }
    let (Some(src), Some(dst)) = (source.ty.int_kind(), to.int_kind()) else {
        let (from_p, to_p) = ctx.pretty_pair(&source.ty, &to);
        ctx.err(SemanticError::checked_narrow_not_integer(
            &from_p, &to_p, span,
        ));
        return ctx.make_error(span, to);
    };
    // A target that holds every value of the source checks nothing: the trap
    // could not fire, and a reader who wrote `narrowChecked` there believes a check
    // is happening. Reported rather than silently lowered as a widening.
    let target = Interval::of_kind(dst);
    if Interval::of_kind(src).le(target) {
        let (from_p, to_p) = ctx.pretty_pair(&source.ty, &to);
        ctx.err(SemanticError::checked_narrow_is_lossless(
            &from_p, &to_p, span,
        ));
        return ctx.make_error(span, to);
    }
    // The two verdicts are the kernel lattice against the target's window:
    // contained means the assertion is discharged, disjoint means it can only
    // fail. Both arms match `Range` first, so ⊥ — an operand no execution
    // reaches — keeps the checked form rather than being read as either proof.
    let proven = infer_range(&source, &ctx.fn_ctx.bounds_scope).to_interval();
    let kind = match proven {
        // Provably a `T` on every path: the assertion is already discharged,
        // so the conversion is the plain one and no branch is emitted.
        Interval::Range { .. } if proven.le(target) => CastKind::IntTruncation,
        // Provably never a `T`: the trap fires on every execution, which is
        // a program that cannot run — said now rather than at run time.
        Interval::Range { lo, hi } if proven.meet(target).is_empty() => {
            ctx.err(SemanticError::checked_narrow_always_traps(
                &narrowing::proven_range(lo, hi),
                &to,
                (dst.min(), dst.max()),
                span,
            ));
            return ctx.make_error(span, to);
        }
        _ => CastKind::CheckedIntNarrowing,
    };
    ctx.make_expr(
        span,
        to.clone(),
        HirExprKind::Cast(HirCastExpr {
            // Re-stamped by `hir_analyses::scalar_signedness` off the operand
            // type, which is what decides the compare predicates and the
            // widening into the trap's `i64` (CONV-001).
            signedness: ScalarSignedness::default(),
            expr: Box::new(source),
            to,
            kind,
            narrowing_fit: Default::default(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ops::CastKind;

    use axle_hir::expr::HirExprKind;
    use axle_hir::visitor;

    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

    /// Collects the kind of every cast a body carries.
    struct CastKinds {
        kinds: Vec<CastKind>,
    }

    impl axle_hir::visitor::HirVisit for CastKinds {
        fn visit_expr(&mut self, e: &axle_hir::expr::HirExpr) {
            if let HirExprKind::Cast(c) = &e.kind {
                self.kinds.push(c.kind);
            }
            visitor::walk_hir_expr(self, e);
        }
    }

    /// The kind stamped on the single cast of a one-function fixture.
    fn cast_kind(src: &str) -> CastKind {
        use axle_hir::visitor::HirVisit;
        let prog = analyze_code(src).expect("the fixture compiles");
        let mut seen = CastKinds { kinds: Vec::new() };
        for f in &prog.functions {
            seen.visit_block(&f.body);
        }
        assert_eq!(seen.kinds.len(), 1, "the fixture carries exactly one cast");
        seen.kinds[0]
    }

    /// An operand no range bounds keeps its check: this is the whole point
    /// of the intrinsic, so the stamp must be the checked kind.
    #[test]
    fn test_checked_narrow_unprovable_operand_keeps_its_check() {
        assert_eq!(
            cast_kind("fn f(n : i32) : i8 { return narrowChecked<i8>(n); }"),
            CastKind::CheckedIntNarrowing
        );
    }

    /// An operand proven inside the target's range needs no check — the
    /// assertion is discharged, so the node is the plain conversion and
    /// codegen emits no branch.
    #[test]
    fn test_checked_narrow_proven_fit_lowers_without_a_check() {
        assert_eq!(
            cast_kind("fn f() : i8 { let x : i32 = 12; return narrowChecked<i8>(x); }"),
            CastKind::IntTruncation
        );
    }

    /// The four shapes refused at compile time, each for its own reason:
    /// a trap that always fires, a check that can never fire, a
    /// non-integer pair, and a call that is not `narrowChecked<T>(x)`.
    #[test]
    fn test_checked_narrow_refusals_are_reported() {
        for src in [
            "fn f() : i8 { let x : i32 = 300; return narrowChecked<i8>(x); }",
            "fn f(n : i32) : i64 { return narrowChecked<i64>(n); }",
            "fn f() : i8 { return narrowChecked<i8>(1.5); }",
            "fn f(n : i32) : i8 { return narrowChecked<i8>(n, n); }",
        ] {
            let errs = analyze_code(src).expect_err("refused");
            assert!(
                errs.iter().any(|e| e.code == ErrorCode::E0001),
                "{src}: {errs:?}"
            );
        }
    }
}
