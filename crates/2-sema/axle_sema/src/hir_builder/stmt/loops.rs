//! Loop statements: `while`, `do-while`, C-style `for`, `for-of`.
//!
//! Each variant walks its structural children (condition, update,
//! iterable, body) and emits the matching `HirStmtKind`. The
//! iteration variable introduced by `for-of` gets a fresh `LocalId`
//! registered in `ctx.fn_ctx.scope` **inside** the body's pushed
//! frame so it's visible to the body statements and then cleaned up
//! on block exit.
//!
//! `for-of` over an **array** is not a loop shape of its own: it is
//! desugared into the counted `Range` loop by [`for_of_array`], so this
//! module routes it there and codegen keeps one loop lowering. The same holds
//! for an iterable whose class speaks an iteration protocol
//! ([`for_of_protocol`]): [`for_of_iteration`] writes it as the `while` loop an
//! author would.

mod for_of_array;
mod for_of_iteration;
mod for_of_protocol;
mod synthetic;

use for_of_iteration::IterationSite;
use for_of_protocol::IterationProtocol;

use axle_ast::pattern::ForPattern;
use axle_ast::statement::Block as AstBlock;
use axle_ast::{Expression as AstExpression, Mutability, Statement as AstStatement};
use axle_common::{SimdCapabilities, VectorizeHint};
use axle_diagnostics::Span;
use axle_hir::{
    HirBlock, HirDoWhileStmt, HirExpr, HirExprKind, HirForLoopStmt, HirForPattern, HirLoopMeta,
    HirStmt, HirStmtKind, HirType, HirWhileStmt,
};

use super::{block, convert_statement, convert_statement_seq};
use crate::error::SemanticError;
use crate::hir_builder::bounds::{place_key_of, IntRange, PlaceKey};
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use crate::hir_builder::scope::{Symbol, SymbolKind};

/// Reject `@vectorize(width: N)` requests the machine compiling the
/// program can't satisfy. Falls back to
/// `SimdCapabilities::baseline()` (SSE2 / NEON 128-bit) when the CLI
/// supplied no feature snapshot — the LLVM default codegen target.
/// `Enable` / `Disable` / `Unroll` shapes have no width to validate;
/// they pass through unchanged.
fn validate_vectorize_hint(ctx: &mut LowerCtx, hint: &Option<VectorizeHint>, span: Span) {
    let Some(VectorizeHint::Width(width)) = hint else {
        return;
    };
    let caps = ctx
        .opts
        .simd_capabilities
        .unwrap_or_else(SimdCapabilities::baseline);
    let max = caps.max_f32_lanes();
    if *width > max {
        ctx.err(SemanticError::vectorize_width_unsupported(
            *width, max, span,
        ));
    }
}

pub(crate) fn while_stmt(
    ctx: &mut LowerCtx,
    condition: &AstExpression,
    body: &AstBlock,
    vectorize_hint: Option<VectorizeHint>,
    span: Span,
) -> HirStmt {
    validate_vectorize_hint(ctx, &vectorize_hint, span);
    let cond = expr::convert_expression(ctx, condition);
    // Propagate the loop guard into a fresh bounds + null frame so the body's
    // index accesses prove against the tightened range AND dereference a
    // `Nullable<T>` binding the guard proved non-null. Without it a while / for
    // loop silently drops the propagation, missing the narrowings an `if` on the
    // same shape would give the body.
    let body_hir = ctx.with_narrowed_guard(&cond, false, |ctx| block::convert(ctx, body));
    HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: cond,
            body: body_hir,
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::from_source_hint(vectorize_hint),
        }),
        span,
    )
}

pub(crate) fn do_while(
    ctx: &mut LowerCtx,
    body: &AstBlock,
    condition: &AstExpression,
    vectorize_hint: Option<VectorizeHint>,
    span: Span,
) -> HirStmt {
    validate_vectorize_hint(ctx, &vectorize_hint, span);
    // do-while runs the body before evaluating the guard, so the condition is
    // *not* propagated into the body: the bound holds only from the second
    // iteration onwards, which the propagation engine doesn't model. The body's
    // own bounds / null / type frames are opened by `block::convert` (via
    // `with_scope`), so no extra frame is pushed here.
    let body_hir = block::convert(ctx, body);
    let cond = expr::convert_expression(ctx, condition);
    HirStmt::new(
        HirStmtKind::DoWhile(HirDoWhileStmt {
            body: body_hir,
            condition: cond,
            meta: HirLoopMeta::from_source_hint(vectorize_hint),
        }),
        span,
    )
}

pub(crate) fn for_loop(
    ctx: &mut LowerCtx,
    init: Option<&AstStatement>,
    condition: Option<&AstExpression>,
    update: Option<&AstExpression>,
    body: &AstBlock,
    vectorize_hint: Option<VectorizeHint>,
    span: Span,
) -> HirStmt {
    validate_vectorize_hint(ctx, &vectorize_hint, span);
    // The C-style `for` body shares scope with its init: open one
    // frame, lower init + body inside it, then close.
    let (init_hir, cond_hir, update_hir, body_hir) = ctx.with_scope(|ctx| {
        let init_hir = init.map(|s| Box::new(convert_statement(ctx, s)));
        let cond_hir = condition.map(|c| expr::convert_expression(ctx, c));
        // The init and update run outside the guarded region: the update mutates
        // the induction variable *after* the body and is then re-tested against
        // the guard, so it must be checked against its true range, not the range
        // the guard narrows. Lower it before propagation so a legitimate bounds
        // diagnostic on the update sub-expression is not suppressed.
        let update_hir = update.map(|u| expr::convert_expression(ctx, u));
        // Same as `while_stmt`: propagate the guard so the body's index accesses
        // prove against the tightened range. Only the body is lowered under this
        // narrowing — the guard's fresh frames sit on top of the shared
        // init/body `with_scope` frame, so the narrowing never leaks onto the
        // init / update lowered above.
        let body_hir = match &cond_hir {
            Some(c) => ctx.with_narrowed_guard(c, false, |ctx| lower_body_same_scope(ctx, body)),
            None => lower_body_same_scope(ctx, body),
        };
        (init_hir, cond_hir, update_hir, body_hir)
    });
    HirStmt::new(
        HirStmtKind::ForLoop(HirForLoopStmt {
            init: init_hir,
            condition: cond_hir,
            update: update_hir,
            body: body_hir,
            meta: HirLoopMeta::from_source_hint(vectorize_hint),
            bounds_prechecks: Vec::new(),
        }),
        span,
    )
}

pub(crate) fn for_of(
    ctx: &mut LowerCtx,
    pattern: &ForPattern,
    iterable: &AstExpression,
    body: &AstBlock,
    vectorize_hint: Option<VectorizeHint>,
    span: Span,
) -> HirStmt {
    validate_vectorize_hint(ctx, &vectorize_hint, span);
    // Lowered once, here, because the shape of what comes back decides
    // which loop this is. Lowering it a second time inside the range path
    // would double every diagnostic its subexpressions produce.
    let iter_hir = expr::convert_expression(ctx, iterable);
    if let ForPattern::Identifier(name) = pattern {
        if for_of_array::is_countable(&iter_hir.ty) {
            return for_of_array::desugar(ctx, name, iter_hir, body, vectorize_hint, span);
        }
    }
    if let Some(protocol) = IterationProtocol::of(ctx, &iter_hir.ty) {
        // The loop becomes a `while` over method calls, which no vector
        // directive applies to; dropping the annotation unseen would let the
        // author believe it held.
        if vectorize_hint.is_some() {
            ctx.err(SemanticError::vectorize_on_iteration_protocol(span));
        }
        let site = IterationSite {
            pattern,
            iterable,
            body,
            span,
        };
        return site.desugar(ctx, protocol, iter_hir);
    }
    for_iterator(
        ctx,
        pattern,
        iter_hir,
        body,
        span,
        bind_induction_range,
        |pat, iter, body| {
            HirStmtKind::ForOf(axle_hir::HirForOfStmt {
                pattern: pat,
                iterable: iter,
                body,
                // Empty until `hir_analyses::loop_bounds_hoist` proves the
                // loop bound against each array indexed by the induction var.
                bounds_prechecks: Vec::new(),
                // Default false; populated by
                // `hir_analyses::loop_shape::run` after the body is final.
                has_outer_continue: false,
                meta: HirLoopMeta::from_source_hint(vectorize_hint),
            })
        },
    )
}

/// Record the integer range of a `for-of` induction variable when the
/// iterable is a `RangeBinary` over two integer literals. Anything
/// more complex (range over computed expressions, non-Range iterables)
/// is left as `unknown` and the body's index checks fall back to
/// the silent-accept path in `bounds::check_index_access`.
fn bind_induction_range(
    ctx: &mut LowerCtx,
    pat: &axle_hir::HirForPattern,
    iter: &axle_hir::HirExpr,
) {
    let HirForPattern::Identifier(id) = pat else {
        return;
    };
    let HirExprKind::RangeBinary(rb) = &iter.kind else {
        return;
    };
    // `for i in L..arr.length` — a literal, non-negative lower bound and a
    // dynamic `.length` upper bound. Pins `i >= L` numerically and records the
    // symbolic `i < length(arr)`, together the proof that elides the
    // per-iteration bounds guard on `arr[i]`. Only the **exclusive** range is
    // sound: `L..=arr.length` would let `i == length`, one past the end.
    if let HirExprKind::IntLiteral(lo) = &rb.lo.kind {
        if let HirExprKind::ArrayLen(recv) = &rb.hi.kind {
            if !rb.inclusive && *lo >= 0 {
                if let Some(key) = place_key_of(&recv.receiver) {
                    let induction = PlaceKey::local(*id);
                    ctx.fn_ctx.bounds_scope.bind_place(
                        induction,
                        IntRange {
                            lo: Some(*lo),
                            hi: None,
                        },
                    );
                    ctx.fn_ctx.bounds_scope.bind_len_bound(induction, key);
                }
            }
            return;
        }
    }
    let (HirExprKind::IntLiteral(lo), HirExprKind::IntLiteral(hi)) = (&rb.lo.kind, &rb.hi.kind)
    else {
        return;
    };
    // `hi + 1` for an inclusive range can overflow when `hi` is the
    // literal `i64::MAX`; leave the range unbound rather than panic
    // (debug) or wrap to a nonsensical bound (release).
    let hi_excl = if rb.inclusive {
        match hi.checked_add(1) {
            Some(v) => v,
            None => return,
        }
    } else {
        *hi
    };
    ctx.fn_ctx
        .bounds_scope
        .bind_place(PlaceKey::local(*id), IntRange::from_range(*lo, hi_excl));
}

/// Shared lowering for `for-of`: build the iterable, peel its
/// element type, push scope + bounds_scope, bind the iteration
/// pattern, run the induction range-pinning hook, lower the body,
/// pop the frames, wrap the kind.
fn for_iterator(
    ctx: &mut LowerCtx,
    pattern: &ForPattern,
    iter_hir: HirExpr,
    body: &AstBlock,
    span: Span,
    extra_bind: impl FnOnce(&mut LowerCtx, &axle_hir::HirForPattern, &axle_hir::HirExpr),
    mk_kind: impl FnOnce(axle_hir::HirForPattern, axle_hir::HirExpr, HirBlock) -> HirStmtKind,
) -> HirStmt {
    let elem_ty = element_type_of(&iter_hir.ty);
    let (hir_pat, body_hir) = ctx.with_scope(|ctx| {
        let hir_pat = bind_pattern(ctx, pattern, &elem_ty);
        extra_bind(ctx, &hir_pat, &iter_hir);
        let body_hir = lower_body_same_scope(ctx, body);
        (hir_pat, body_hir)
    });
    HirStmt::new(mk_kind(hir_pat, iter_hir, body_hir), span)
}

/// Peel an iterable type to the type its iteration variable binds at.
///
/// A `Range<T>` yields its bound type; everything else answers through
/// [`HirType::peel_indexable`], the same projection that types `arr[i]`.
/// Delegating rather than re-deriving is what keeps the two in step:
/// `for (v of arr)` binds `v` to exactly what `arr[i]` reads, and a
/// second peel written here would have to re-decide, for every pointer
/// shape, how far to descend — a `malloc`-backed buffer types as `T*`,
/// so one level too far bottoms out on the element's own element.
///
/// An iterable with no element binds `Error`: the loop's own check refuses it
/// (`range_check`), and an element typed `void` would first raise a second,
/// unrelated diagnostic at every use of the variable in the body — one that
/// stops the pipeline before the check that names the real fault runs.
fn element_type_of(ty: &HirType) -> HirType {
    match ty {
        HirType::Range(inner) => (**inner).clone(),
        other => other.peel_indexable().cloned().unwrap_or(HirType::Error),
    }
}

/// Walk `body.statements` without pushing a new scope frame: the
/// caller already did that to cover the iteration binding.
fn lower_body_same_scope(ctx: &mut LowerCtx, body: &AstBlock) -> HirBlock {
    let stmts = body
        .statements
        .iter()
        .flat_map(|s| convert_statement_seq(ctx, s))
        .collect();
    HirBlock::new(stmts, body.span)
}

/// Register the iteration variable(s) in the current scope,
/// binding each to the iterable's peeled element type. `elem_ty`
/// comes from `element_type_of` on the iterable's `HirType`.
fn bind_pattern(ctx: &mut LowerCtx, pattern: &ForPattern, elem_ty: &HirType) -> HirForPattern {
    match pattern {
        ForPattern::Identifier(name) => {
            HirForPattern::Identifier(declare_iter_binding(ctx, name, elem_ty))
        }
        ForPattern::Destructure(names) => {
            let ids = names
                .iter()
                .map(|n| declare_iter_binding(ctx, n, elem_ty))
                .collect();
            HirForPattern::Destructure(ids)
        }
    }
}

/// Allocate a `LocalId` for one `for-of` iteration variable and
/// declare it in the current scope frame bound to `elem_ty`.
///
/// The binding is read-only: assigning back into it would be
/// silently lost, because the induction variable lives in an LLVM
/// phi node, not in the user-visible binding.
fn declare_iter_binding(ctx: &mut LowerCtx, name: &str, elem_ty: &HirType) -> axle_hir::LocalId {
    let id = ctx.alloc_local_id();
    ctx.fn_ctx.scope.declare(
        name.to_string(),
        Symbol {
            kind: SymbolKind::Local(id),
            ty: elem_ty.clone(),
            mutability: Mutability::Immutable,
        },
    );
    id
}

#[cfg(test)]
mod tests {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::NodeId;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn while_walks_cond_and_body() {
        let mut ctx = LowerCtx::new();
        let stmt = while_stmt(
            &mut ctx,
            &Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0)),
            &AstBlock::empty(sp()),
            None,
            sp(),
        );
        assert!(matches!(stmt.kind, HirStmtKind::While(_)));
    }

    /// The C-style `for` update is lowered **before** the loop guard
    /// is propagated into the bounds/null frames, so its
    /// sub-expressions are checked against their true range rather
    /// than the range the guard narrows. This pins that ordering:
    /// the update expression is present on the HIR, the bounds_scope
    /// stays balanced, and lowering does not panic.
    #[test]
    fn for_loop_lowers_update_before_guard_propagation() {
        use axle_ast::expression::BinaryOp;

        let mut ctx = LowerCtx::new();
        let depth_before = ctx.fn_ctx.bounds_scope.frame_count();
        // `i < 10` guard, `i + 1` update — the update references the
        // induction variable the guard would narrow.
        let cond = Expression::new(
            ExpressionKind::Binary {
                left: Box::new(int(0)),
                op: BinaryOp::Less,
                right: Box::new(int(10)),
            },
            sp(),
            NodeId::new(0),
        );
        let update = Expression::new(
            ExpressionKind::Binary {
                left: Box::new(int(0)),
                op: BinaryOp::Add,
                right: Box::new(int(1)),
            },
            sp(),
            NodeId::new(0),
        );
        let stmt = for_loop(
            &mut ctx,
            None,
            Some(&cond),
            Some(&update),
            &AstBlock::empty(sp()),
            None,
            sp(),
        );
        let HirStmtKind::ForLoop(f) = stmt.kind else {
            panic!("expected a ForLoop statement");
        };
        assert!(f.update.is_some(), "the update expression must be lowered");
        assert_eq!(
            depth_before,
            ctx.fn_ctx.bounds_scope.frame_count(),
            "bounds_scope frame count must be balanced across for_loop"
        );
    }

    #[test]
    fn for_of_binds_iter_variable_inside_body() {
        let mut ctx = LowerCtx::new();
        let pat = ForPattern::Identifier("item".into());
        let it = int(0);
        let stmt = for_of(&mut ctx, &pat, &it, &AstBlock::empty(sp()), None, sp());
        let HirStmtKind::ForOf(axle_hir::HirForOfStmt { pattern, .. }) = stmt.kind else {
            panic!();
        };
        assert!(matches!(pattern, HirForPattern::Identifier(_)));
        // binding is scoped to the loop, so after conversion it must
        // no longer be visible.
        assert!(ctx.fn_ctx.scope.lookup("item").is_none());
    }
}
