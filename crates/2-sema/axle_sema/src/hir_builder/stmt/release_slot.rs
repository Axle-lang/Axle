//! `releaseSlot(arr, i)` — the statement a container uses to say that one of its
//! element slots no longer owns what it holds.
//!
//! Every other element release hangs off a **store**: the reclaim
//! `element_reclaim` prepends to `self.<arr>[i] = v`, the destructor's per-element
//! walk at teardown. A container that *retires* a slot without storing into it —
//! an open-addressing removal marking a control byte — has neither, and what the
//! slot holds becomes unreachable by an invariant no analysis can see: a `0xFE`
//! in a parallel byte array means no probe will look here again.
//!
//! Neither spelling that looks like it would work does. `self.<arr>[i] = null` is
//! rejected on a template body — `null` flows only into a `Nullable<T>` slot and
//! a container's element is a type parameter — and `free self.<arr>[i]` is a raw
//! deallocation, which on a `string` slot hands the allocator a pointer eight
//! bytes past the block.
//!
//! Lowers to a [`HirStmtKind::ReclaimSlot`] with an **undecided** disposition,
//! because the element type is not known here;
//! `instantiate::element_reclaim::resolve_slot_releases` settles it where the
//! type is concrete and appends the store that clears the slot.
//! [`ArrayElementCleanup::None`] is what an undecided release carries: the
//! resolver discriminates by provenance, not by that value, and `None` releases
//! nothing — so a missed resolution leaves a leak rather than a free of something
//! live.
//!
//! Gated to `unsafe { … }` like `setUnchecked`, and for a stronger reason: the
//! caller asserts that nothing will read the slot again, and asserting it wrongly
//! makes the next read a use-after-free.

use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{
    AccessBytes, ArrayElementCleanup, BoundsCheckPolicy, HirExprKind, HirIndexExpr, HirLenSource,
    HirStmt, HirStmtKind, HirType, IndexSignedness, PassId, Reason, Stamped,
};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;

/// Reserved intrinsic name.
pub(crate) const RELEASE_SLOT: &str = "releaseSlot";

/// `true` when `expr` is a call to the intrinsic. The one predicate both
/// consumers share: the statement dispatcher, which lowers it, and the block
/// converter, which must not mistake it for a trailing value expression.
pub(crate) fn is_release_slot(expr: &AstExpression) -> bool {
    call_args(expr).is_some()
}

/// Recognise `releaseSlot(arr, i);` in statement position and lower it.
/// Returns `None` for every other statement so the ordinary
/// expression-statement path runs.
pub(crate) fn try_release_slot(
    ctx: &mut LowerCtx,
    expr: &AstExpression,
    span: Span,
) -> Option<HirStmt> {
    let args = call_args(expr)?;
    Some(lower(ctx, args, span))
}

/// The argument list of a call to the intrinsic, or `None` for anything else.
fn call_args(expr: &AstExpression) -> Option<&[AstExpression]> {
    let ExpressionKind::FunctionCall { callee, args, .. } = &expr.kind else {
        return None;
    };
    let ExpressionKind::Identifier(name) = &callee.kind else {
        return None;
    };
    (name == RELEASE_SLOT).then_some(args.as_slice())
}

/// Build the unresolved reclaim, or a placeholder statement once a diagnostic
/// has been raised. Every exit is a statement, so the surrounding block stays
/// walkable after an error.
fn lower(ctx: &mut LowerCtx, args: &[AstExpression], span: Span) -> HirStmt {
    if !ctx.in_unsafe() {
        ctx.err(SemanticError::unchecked_index_outside_unsafe(
            RELEASE_SLOT,
            span,
        ));
        ctx.walk_args_for_errors(args);
        return placeholder(ctx, span);
    }
    if args.len() != 2 {
        ctx.err(SemanticError::wrong_argument_count(2, args.len(), span));
        ctx.walk_args_for_errors(args);
        return placeholder(ctx, span);
    }

    let receiver = convert_expression(ctx, &args[0]);
    let idx = convert_expression(ctx, &args[1]);
    if !matches!(idx.ty, HirType::Unit | HirType::Error) && !idx.ty.is_integer() {
        let found = ctx.pretty_type(&idx.ty);
        ctx.err(SemanticError::array_index_not_integer(&found, idx.span));
    }
    // The element type is read here only to type the place. On a template body
    // it is a `TypeParam`, which is precisely why the disposition is decided at
    // instantiation and not now.
    let elem = receiver
        .ty
        .peel_indexable()
        .cloned()
        .unwrap_or(HirType::Unit);

    let place = ctx.make_expr(
        span,
        elem,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::default(),
            // The slot the caller names is one it has just probed; the
            // release addresses it exactly as an unchecked access would.
            check: Stamped::new(
                BoundsCheckPolicy::Elided,
                PassId::Lowering,
                Reason::SynthesisedInBounds,
            ),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    HirStmt::new(
        HirStmtKind::ReclaimSlot {
            place,
            cleanup: ArrayElementCleanup::None,
        },
        span,
    )
}

/// A post-diagnostic statement: an `Error` expression, the same placeholder the
/// statement dispatcher uses for a shape the language forbids.
fn placeholder(ctx: &mut LowerCtx, span: Span) -> HirStmt {
    let err = ctx.make_error(span, HirType::Unit);
    HirStmt::new(HirStmtKind::Expression(err), span)
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    /// The release skips the bounds guard, so a call outside `unsafe` is refused
    /// with the unchecked-index code, whatever the arguments are.
    #[test]
    fn test_release_slot_outside_unsafe_is_refused_e0708() {
        let (_, errors) = analyze_code_recovering("fn main() : void { releaseSlot(a, 0); }\n");
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0708),
            "{errors:?}"
        );
    }

    /// Inside `unsafe` the arity is still checked: the intrinsic takes the array and
    /// the index, and one argument is a count error, not a silent release.
    #[test]
    fn test_release_slot_with_one_argument_is_refused_e0006() {
        let (_, errors) =
            analyze_code_recovering("fn main() : void { unsafe { releaseSlot(a); } }\n");
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0006),
            "{errors:?}"
        );
    }

    /// The same call with the array in scope and `unsafe` around it is not refused
    /// for either reason. The refusals above are what show the checks run.
    #[test]
    fn test_release_slot_in_unsafe_with_an_array_is_accepted() {
        let (_, errors) = analyze_code_recovering(
            "fn main() : void { let mut a : i32[] = new i32[4]; unsafe { releaseSlot(a, 0); } }\n",
        );
        assert!(
            !errors
                .iter()
                .any(|e| e.code == ErrorCode::E0708 || e.code == ErrorCode::E0006),
            "{errors:?}"
        );
    }
}
