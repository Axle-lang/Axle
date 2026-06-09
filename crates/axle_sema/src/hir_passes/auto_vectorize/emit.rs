//! HIR construction for the vectorised rewrite — the builder half of
//! [`super`]. Turns a classified [`VectorPlan`] into
//! `Block{ vector_main_loop ; scalar_tail }` and rebuilds the scalar RHS
//! as a `Vec<elem, lanes>` value via [`Vectorizer::build_vec`].
//!
//! Every method mints fresh `HirNodeId`s off the shared allocator and is
//! `pub(super)` so the classifier in [`super`] can drive it.

use super::{is_local, single_index_assign, VecCtx, VectorPlan, Vectorizer};
use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    ArithOp, CmpOp, HirArithBinary, HirAssignExpr, HirBlock, HirCallExpr, HirCallTarget,
    HirCmpBinary, HirExpr, HirExprKind, HirForLoopStmt, HirForOfStmt, HirForPattern, HirIndexExpr,
    HirLValue, HirLocal, HirNodeId, HirRangeBinary, HirStmt, HirStmtKind, HirType, HirVariableDecl,
    LocalId, VectorOp, VectorShape,
};

/// Source name given to the synthesised vector-loop induction local.
const AUTOVEC_IV_NAME: &str = "autovec.iv";

impl Vectorizer<'_> {
    pub(super) fn fresh(&mut self) -> HirNodeId {
        self.ids.fresh()
    }

    /// Recursively rebuild the scalar RHS as a `Vec<elem, lanes>` value:
    /// each same-index load `s[induction]` becomes a `VectorLoad` over
    /// the vector loop's own induction `iv`, each loop-invariant scalar
    /// becomes a `Splat`, and `+ - * /` stay as a Vec-typed
    /// `ArithBinary`. Returns `None` for any shape that can't be
    /// vectorised (a shifted / foreign index, `i` used as a value, a
    /// non-arith op, a side-effecting or wrong-typed leaf).
    pub(super) fn build_vec(&mut self, expr: &HirExpr, ctx: &VecCtx) -> Option<HirExpr> {
        match &expr.kind {
            HirExprKind::Index(HirIndexExpr { receiver, idx, .. }) => {
                if !is_local(idx, ctx.induction) {
                    return None;
                }
                let src_elem = receiver.ty.peel_indexable()?;
                if src_elem != &ctx.elem_ty {
                    return None;
                }
                let iv_ref = self.local_ref(ctx.iv, &ctx.iv_ty, expr.span);
                Some(self.vector_call(
                    ctx.shape,
                    VectorOp::Load,
                    vec![(**receiver).clone(), iv_ref],
                    expr.span,
                ))
            }
            // Loop-invariant scalar leaf → Splat. A `Local` other than
            // the induction is invariant (the body is a single store, so
            // nothing else is reassigned in the loop); the induction
            // itself as a *value* varies per lane and is rejected.
            HirExprKind::Local(id) => {
                if *id == ctx.induction || expr.ty != ctx.elem_ty {
                    return None;
                }
                Some(self.splat(expr, ctx.shape))
            }
            HirExprKind::Param(_) | HirExprKind::IntLiteral(_) | HirExprKind::FloatLiteral(_) => {
                if expr.ty != ctx.elem_ty {
                    return None;
                }
                Some(self.splat(expr, ctx.shape))
            }
            // `Div` is deliberately excluded: the scalar float path
            // traps on a zero divisor (`ops::arith::arith_float`), but
            // the Vec-typed `arith_vector` path emits a bare `fdiv` with
            // no per-lane guard — vectorising a division would silently
            // drop that trap. `+ - *` have no such divisor-zero
            // semantics, so a loop containing `/` is left scalar (and
            // keeps its guard).
            HirExprKind::ArithBinary(ab)
                if matches!(ab.op, ArithOp::Add | ArithOp::Sub | ArithOp::Mul) =>
            {
                let lhs = self.build_vec(&ab.lhs, ctx)?;
                let rhs = self.build_vec(&ab.rhs, ctx)?;
                let vec_ty = ctx.shape.vec();
                Some(HirExpr::new(
                    self.fresh(),
                    expr.span,
                    vec_ty.clone(),
                    HirExprKind::ArithBinary(HirArithBinary {
                        op: ab.op,
                        lhs: Box::new(lhs),
                        rhs: Box::new(rhs),
                        unified_ty: vec_ty,
                    }),
                ))
            }
            _ => None,
        }
    }

    /// Build `Block{ vector_main_loop ; scalar_tail }` replacing the
    /// original `for`. Returns `None` (loop left scalar) if the body
    /// can't be rebuilt — `analyze` already proved it can, so this is a
    /// belt-and-braces fallback that never panics rather than an
    /// `expect` on an inter-function contract.
    pub(super) fn emit(&mut self, plan: VectorPlan) -> Option<HirStmt> {
        let width = plan.shape.lanes as i64;
        let main = self.emit_vector_main(&plan, width)?;
        let tail = self.emit_scalar_tail(&plan);
        Some(HirStmt::new(
            HirStmtKind::Block(HirBlock::new(vec![main, tail], plan.span)),
            plan.span,
        ))
    }

    /// `for (iv = lo; iv < n_vec; iv += width) { d[iv] = <vec expr> }` as
    /// a C-style `HirForLoopStmt` with its own fresh induction. `None`
    /// if the body shape does not match (cannot happen post-`analyze`).
    fn emit_vector_main(&mut self, plan: &VectorPlan, width: i64) -> Option<HirStmt> {
        let span = plan.span;
        let ty = plan.iv_ty.clone();

        // Validate the body shape BEFORE mutating `f.locals`, so a
        // (post-`analyze` unreachable) mismatch can't strand an orphaned
        // induction local with no `VariableDecl` to bind its slot.
        let value = (*single_index_assign(&plan.body)?.value).clone();

        // Now register the vector loop's own fresh induction. `build_vec`
        // is the only step left that can fail; if it does, roll the local
        // back so `f.locals` is unchanged on the `None` path.
        let iv = self.fresh_local(&ty, span)?;
        let ctx = VecCtx {
            induction: plan.induction,
            iv,
            iv_ty: ty.clone(),
            elem_ty: plan.shape.elem.to_hir_type(),
            shape: plan.shape,
        };
        let vec_value = match self.build_vec(&value, &ctx) {
            Some(v) => v,
            None => {
                self.locals.pop();
                return None;
            }
        };

        // init: `let iv = lo` — a VariableDecl binds the fresh slot so
        // codegen allocates it (an assignment to an unbound local fails).
        let init = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: iv,
                name: AUTOVEC_IV_NAME.to_string(),
                ty: ty.clone(),
                init: Some(plan.lo.clone()),
                mutability: Mutability::Mutable,
            }),
            span,
        );

        // cond: `iv < n_vec`
        let iv_ref = self.local_ref(iv, &ty, span);
        let n_vec = self.build_n_vec(plan, width);
        let cond = HirExpr::new(
            self.fresh(),
            span,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(iv_ref),
                rhs: Box::new(n_vec),
                unified_ty: ty.clone(),
            }),
        );

        // update: `iv = iv + width`
        let iv_ref2 = self.local_ref(iv, &ty, span);
        let w_lit = self.int_lit(width, &ty, span);
        let step = self.arith(ArithOp::Add, iv_ref2, w_lit, &ty, span);
        let update = self.assign_local(iv, step, span);

        // body: `d[iv] = <vectorised rhs, indexed by iv>`
        let iv_ref3 = self.local_ref(iv, &ty, span);
        let dst = plan.dst.clone();
        let store = self.vector_call(
            plan.shape,
            VectorOp::Store,
            vec![dst, iv_ref3, vec_value],
            span,
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(store), span)],
            span,
        );
        Some(HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: Some(Box::new(init)),
                condition: Some(cond),
                update: Some(update),
                body,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::default(),
            }),
            span,
        ))
    }

    /// `for i of n_vec..hi { <original body> }` — the remainder the
    /// vector loop didn't cover, reusing the original scalar body and the
    /// original `for-of` induction.
    fn emit_scalar_tail(&mut self, plan: &VectorPlan) -> HirStmt {
        let span = plan.span;
        let width = plan.shape.lanes as i64;
        let n_vec = self.build_n_vec(plan, width);
        let iterable = HirExpr::new(
            self.fresh(),
            span,
            HirType::Range(Box::new(plan.iv_ty.clone())),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: plan.inclusive,
                lo: Box::new(n_vec),
                hi: Box::new(plan.hi.clone()),
                signedness: plan.range_signedness,
            }),
        );
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(plan.induction),
                iterable,
                body: plan.body.clone(),
                vectorize_hint: None,
                has_outer_continue: false,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::default(),
            }),
            span,
        )
    }

    /// `n_vec = lo + ((hi - lo [+1 if inclusive]) / width) * width` — the
    /// largest multiple-of-`width` offset the vector loop covers. `lo`
    /// and `hi` are pure (checked in `analyze`), so duplicating them
    /// across the main-loop condition and the tail's lower bound is
    /// side-effect-free.
    fn build_n_vec(&mut self, plan: &VectorPlan, width: i64) -> HirExpr {
        let span = plan.span;
        let ty = plan.iv_ty.clone();
        let span_expr = self.arith(ArithOp::Sub, plan.hi.clone(), plan.lo.clone(), &ty, span);
        let count = if plan.inclusive {
            let one = self.int_lit(1, &ty, span);
            self.arith(ArithOp::Add, span_expr, one, &ty, span)
        } else {
            span_expr
        };
        let w_div = self.int_lit(width, &ty, span);
        let chunks = self.arith(ArithOp::Div, count, w_div, &ty, span);
        let w_mul = self.int_lit(width, &ty, span);
        let aligned = self.arith(ArithOp::Mul, chunks, w_mul, &ty, span);
        self.arith(ArithOp::Add, plan.lo.clone(), aligned, &ty, span)
    }

    /// Register a fresh `Alloca`-backed local of type `ty` and return its
    /// id — the vector main loop's own induction counter.
    ///
    /// A `LocalId` is resolved by value, not position: codegen's
    /// `current_local` does `f.locals.iter().find(|l| l.id == id)`. The
    /// `locals` vec is therefore neither guaranteed sorted nor gap-free
    /// (lowering can append induction / temporary locals out of id
    /// order), so the next collision-free id is **one past the current
    /// maximum**, never `locals.len()` — `len()` would alias an existing
    /// id whenever the vec is unsorted, silently corrupting the loop.
    ///
    /// `None` if the `LocalId` (`u32`) space is exhausted — unreachable
    /// for any real program, but checked rather than wrapped so the
    /// fresh id can never alias `0`. The caller then leaves the loop
    /// scalar.
    fn fresh_local(&mut self, ty: &HirType, span: Span) -> Option<LocalId> {
        let next = match self.locals.iter().map(|l| l.id.0).max() {
            Some(m) => m.checked_add(1)?,
            None => 0,
        };
        let id = LocalId::new(next);
        self.locals.push(HirLocal {
            id,
            name: AUTOVEC_IV_NAME.to_string(),
            ty: ty.clone(),
            span,
            ..HirLocal::default()
        });
        Some(id)
    }

    fn splat(&mut self, scalar: &HirExpr, shape: VectorShape) -> HirExpr {
        self.vector_call(shape, VectorOp::Splat, vec![scalar.clone()], scalar.span)
    }

    fn vector_call(
        &mut self,
        shape: VectorShape,
        op: VectorOp,
        args: Vec<HirExpr>,
        span: Span,
    ) -> HirExpr {
        let ty = match op {
            VectorOp::Store => HirType::Unit,
            _ => shape.vec(),
        };
        HirExpr::new(
            self.fresh(),
            span,
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape, op },
                args,
                callee_span: span,
                effect: Default::default(),
            }),
        )
    }

    fn arith(
        &mut self,
        op: ArithOp,
        lhs: HirExpr,
        rhs: HirExpr,
        ty: &HirType,
        span: Span,
    ) -> HirExpr {
        HirExpr::new(
            self.fresh(),
            span,
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty.clone(),
            }),
        )
    }

    /// `id = value` as an assignment expression (its value type is `Unit`).
    fn assign_local(&mut self, id: LocalId, value: HirExpr, span: Span) -> HirExpr {
        HirExpr::new(
            self.fresh(),
            span,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(id),
                value: Box::new(value),
            }),
        )
    }

    fn local_ref(&mut self, id: LocalId, ty: &HirType, span: Span) -> HirExpr {
        HirExpr::new(self.fresh(), span, ty.clone(), HirExprKind::Local(id))
    }

    fn int_lit(&mut self, v: i64, ty: &HirType, span: Span) -> HirExpr {
        HirExpr::new(self.fresh(), span, ty.clone(), HirExprKind::IntLiteral(v))
    }
}
