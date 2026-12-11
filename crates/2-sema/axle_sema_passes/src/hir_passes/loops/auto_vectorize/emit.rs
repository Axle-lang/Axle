//! HIR construction for the vectorised rewrite — the builder half of
//! [`super`]. Turns a classified [`VectorPlan`] into
//! `Block{ vector_main_loop ; scalar_tail }` and rebuilds the scalar RHS
//! as a `Vec<elem, lanes>` value via [`Vectorizer::build_vec`].
//!
//! The residual is dropped — and the rewrite is the bare main loop — when
//! the trip count is a literal exact multiple of the width
//! (`LaneSpan::tail_is_statically_empty`). It carries no
//! `bounds_prechecks`, so an unreachable residual is a live guard and a
//! live panic block that nothing downstream removes.
//!
//! Every method mints fresh `HirNodeId`s off the shared allocator. `build_vec`
//! and `emit` are `pub(super)`, reached by the classifier in [`super`];
//! `build_n_vec` and `fresh_local` are `pub(super)` for the sibling `reduce`
//! module; `try_build_fma` and the two loop emitters stay private to this file.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, CmpOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::vector::VectorOp;
use axle_hir_core::verdict::FpMode;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{
    HirArithBinary, HirCmpBinary, HirExpr, HirExprKind, HirIndexExpr, HirRangeBinary,
};
use axle_hir::program::HirLocal;
use axle_hir::stmt::{
    HirBlock, HirForLoopStmt, HirForOfStmt, HirForPattern, HirStmt, HirStmtKind, HirVariableDecl,
};

use crate::hir_passes::loops::auto_vectorize::bounds::{IndexedBuffer, LaneSpan};
use crate::hir_passes::loops::auto_vectorize::refusal::{
    BODY_NOT_SINGLE_INDEX_STORE, RHS_NOT_A_SAME_INDEX_REBUILD,
};
use crate::hir_passes::loops::auto_vectorize::{
    exhausted, shape_refusal, Refusal, VecBuild, VecCtx, VectorPlan, Vectorizer,
};

/// Source name given to a synthesised vector-loop local (induction or
/// accumulator).
pub(super) const AUTOVEC_IV_NAME: &str = "autovec.iv";

impl Vectorizer<'_> {
    /// Recursively rebuild the scalar RHS as a `Vec<elem, lanes>` value:
    /// each same-index load `s[induction]` becomes a `VectorLoad` over
    /// the vector loop's own induction `iv`, each loop-invariant scalar
    /// becomes a `Splat`, and `+ - *` (plus `/` by a provably safe literal
    /// divisor) stay as a Vec-typed `ArithBinary`, integer ones only when
    /// they wrap or are proven in range. Returns `None` for any shape that
    /// can't be vectorised (a shifted / foreign index, `i` used as a value, a
    /// non-arith op, a side-effecting or wrong-typed leaf).
    ///
    /// The [`VecBuild`] carries out every `Index` receiver this walk read,
    /// so the caller proves the bounds of exactly the buffers the rebuild
    /// loads from — the admitted shapes and the proved buffers come from
    /// one traversal and cannot drift apart.
    pub(super) fn build_vec<'e>(
        &mut self,
        expr: &'e HirExpr,
        ctx: &VecCtx,
    ) -> Option<VecBuild<'e>> {
        match &expr.kind {
            HirExprKind::Index(HirIndexExpr {
                receiver,
                idx,
                check,
                len_source,
                ..
            }) => {
                // Evaluated once per vector, not once per element.
                if !idx.is_local(ctx.induction) || !receiver.names_one_buffer() {
                    return None;
                }
                let src_elem = receiver.ty.peel_indexable()?;
                if src_elem != &ctx.elem_ty {
                    return None;
                }
                let iv_ref = self.local_ref(ctx.iv, &ctx.iv_ty, expr.span);
                let load = self.vector_call(
                    ctx.shape,
                    VectorOp::Load,
                    vec![(**receiver).clone(), iv_ref],
                    expr.span,
                );
                Some(VecBuild {
                    expr: load,
                    buffers: vec![IndexedBuffer {
                        receiver: receiver.as_ref(),
                        check: check.value,
                        len_source: *len_source,
                    }],
                })
            }
            // Loop-invariant scalar leaf → Splat. A `Local` other than
            // the induction is invariant (the body is a single store, so
            // nothing else is reassigned in the loop); the induction
            // itself as a *value* varies per lane and is rejected.
            HirExprKind::Local(id) => {
                if *id == ctx.induction || expr.ty != ctx.elem_ty {
                    return None;
                }
                let splat = self.splat(expr, ctx.shape);
                Some(VecBuild::leaf(splat))
            }
            HirExprKind::Param(_) | HirExprKind::IntLiteral(_) | HirExprKind::FloatLiteral(_) => {
                if expr.ty != ctx.elem_ty {
                    return None;
                }
                let splat = self.splat(expr, ctx.shape);
                Some(VecBuild::leaf(splat))
            }
            // An integer `Div` rides along only when its divisor is a literal that
            // provably cannot trap. `arith_vector` emits a per-lane divide guard,
            // so a runtime divisor would still abort — but on a whole chunk rather
            // than the offending element, changing which stores happened first.
            // A constant safe divisor sidesteps the question entirely; anything
            // else keeps the loop scalar. A float `Div` has no guard to abort in.
            //
            // An integer `+ - *` rides along only when lane-wise wrapping computes
            // the same result: a checked operation traps on the element that
            // overflows, which a vector instruction cannot report. Integer negation
            // is a checked operation too, so it stays scalar like the float one
            // (`0.0 - x` differs from `-x` at `+0.0`).
            HirExprKind::ArithBinary(ab)
                if (matches!(ab.op, ArithOp::Add | ArithOp::Sub | ArithOp::Mul)
                    && ab.is_modular_safe())
                    || (matches!(ab.op, ArithOp::Div) && ab.division_cannot_trap()) =>
            {
                if let Some(fma) = self.try_build_fma(ab, ctx, expr.span) {
                    return Some(fma);
                }
                let VecBuild {
                    expr: lhs,
                    buffers: mut receivers,
                } = self.build_vec(&ab.lhs, ctx)?;
                let VecBuild {
                    expr: rhs,
                    buffers: rhs_receivers,
                } = self.build_vec(&ab.rhs, ctx)?;
                receivers.extend(rhs_receivers);
                let vec_ty = ctx.shape.vec();
                let node = self.arith(ab.op, lhs, rhs, &vec_ty, expr.span);
                Some(VecBuild {
                    expr: node,
                    buffers: receivers,
                })
            }
            _ => None,
        }
    }

    /// `a*b + c` (either operand order) → a single [`VectorOp::Fma`].
    ///
    /// The fused form rounds once where the separate multiply and add round
    /// twice, so the result differs. Axle's default [`FpMode::Contract`]
    /// permits exactly that fusion and nothing else; `Strict` forbids it.
    /// The op is float-only (`VectorOp::requires_float`) and needs the
    /// target's FMA unit, so a host without it keeps the two-op form.
    ///
    /// `None` falls through to the ordinary `ArithBinary` path — including
    /// when an operand fails to vectorise, since the caller then rebuilds
    /// it and reaches the same `None`.
    fn try_build_fma<'e>(
        &mut self,
        ab: &'e HirArithBinary,
        ctx: &VecCtx,
        span: Span,
    ) -> Option<VecBuild<'e>> {
        if !matches!(ab.op, ArithOp::Add)
            || !ctx.shape.elem.is_float()
            || !self.caps.has_fma
            || self.fp_mode == FpMode::Strict
        {
            return None;
        }
        let (product, addend) = match (&ab.lhs.kind, &ab.rhs.kind) {
            (HirExprKind::ArithBinary(m), _) if matches!(m.op, ArithOp::Mul) => (m, &*ab.rhs),
            (_, HirExprKind::ArithBinary(m)) if matches!(m.op, ArithOp::Mul) => (m, &*ab.lhs),
            _ => return None,
        };
        let a = self.build_vec(&product.lhs, ctx)?;
        let b = self.build_vec(&product.rhs, ctx)?;
        let c = self.build_vec(addend, ctx)?;
        let mut buffers = a.buffers;
        buffers.extend(b.buffers);
        buffers.extend(c.buffers);
        let call = self.vector_call(ctx.shape, VectorOp::Fma, vec![a.expr, b.expr, c.expr], span);
        Some(VecBuild {
            expr: call,
            buffers,
        })
    }

    /// Build `Block{ vector_main_loop ; scalar_tail }` replacing the
    /// original `for`. Returns `None` (loop left scalar) if the body
    /// can't be rebuilt — `analyze` already proved it can, so this is a
    /// belt-and-braces fallback that never panics rather than an
    /// `expect` on an inter-function contract.
    pub(super) fn emit(&mut self, plan: VectorPlan) -> Result<HirStmt, Refusal> {
        let width = plan.shape.lanes as i128;
        let main = self.emit_vector_main(&plan, width)?;
        let Some(tail) = self.emit_scalar_tail(&plan) else {
            return Ok(main);
        };
        Ok(HirStmt::new(
            HirStmtKind::Block(HirBlock::new(vec![main, tail], plan.span)),
            plan.span,
        ))
    }

    /// `for (iv = lo; iv < n_vec; iv += width) { d[iv] = <vec expr> }` as
    /// a C-style `HirForLoopStmt` with its own fresh induction.
    fn emit_vector_main(&mut self, plan: &VectorPlan, width: i128) -> Result<HirStmt, Refusal> {
        let span = plan.span;
        let ty = plan.iv_ty.clone();

        // Validate the body shape BEFORE mutating `f.locals`, so a
        // (post-`analyze` unreachable) mismatch can't strand an orphaned
        // induction local with no `VariableDecl` to bind its slot.
        let value = (*plan
            .body
            .single_assign()
            .ok_or(shape_refusal(BODY_NOT_SINGLE_INDEX_STORE))?
            .value)
            .clone();

        // Now register the vector loop's own fresh induction. `build_vec`
        // is the only step left that can fail; if it does, roll the local
        // back so `f.locals` is unchanged on the refused path.
        let iv = self.fresh_local(&ty, span).ok_or(exhausted())?;
        let ctx = VecCtx {
            induction: plan.induction,
            iv,
            iv_ty: ty.clone(),
            elem_ty: plan.shape.elem.to_hir_type(),
            shape: plan.shape,
        };
        let vec_value = match self.build_vec(&value, &ctx) {
            Some(v) => v.expr,
            None => {
                self.locals.pop();
                self.next_local -= 1;
                return Err(shape_refusal(RHS_NOT_A_SAME_INDEX_REBUILD));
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
        let n_vec = self.build_n_vec(plan.lane_span(), &ty, width, span);
        let cond = self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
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

        // Each owed guard, restated against the end of the span the lanes
        // cover (`super::bounds`).
        let mut bounds_prechecks = Vec::with_capacity(plan.prechecks.len());
        for owed in &plan.prechecks {
            let end = self.build_n_vec(plan.lane_span(), &ty, width, span);
            bounds_prechecks.push(owed.against(end, &mut |v| self.int_lit(v, &ty, span)));
        }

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
        Ok(HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: Some(Box::new(init)),
                condition: Some(cond),
                update: Some(update),
                body,
                meta: Default::default(),
                bounds_prechecks,
            }),
            span,
        ))
    }

    /// `for i of n_vec..hi { <original body> }` — the remainder the
    /// vector loop didn't cover, reusing the original scalar body and the
    /// original `for-of` induction.
    ///
    /// `None` when [`LaneSpan::tail_is_statically_empty`] proves the
    /// remainder cannot run: the vector loop covers the whole span and the
    /// residual would be a bounds-guarded, panic-block-carrying loop over
    /// an empty range.
    fn emit_scalar_tail(&mut self, plan: &VectorPlan) -> Option<HirStmt> {
        if plan.lane_span().tail_is_statically_empty(plan.shape.lanes) {
            return None;
        }
        let span = plan.span;
        let width = plan.shape.lanes as i128;
        let n_vec = self.build_n_vec(plan.lane_span(), &plan.iv_ty, width, span);
        let iterable = self.build_expr(
            span,
            HirType::Range(Box::new(plan.iv_ty.clone())),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: plan.inclusive,
                lo: Box::new(n_vec),
                hi: Box::new(plan.hi.clone()),
                signedness: plan.range_signedness,
            }),
        );
        Some(HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(plan.induction),
                iterable,
                body: plan.body.clone(),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            span,
        ))
    }

    /// `n_vec = lo + ((hi - lo [+1 if inclusive]) / width) * width` — the
    /// largest multiple-of-`width` offset the vector loop covers. `lo` and
    /// `hi` are pure (checked in `analyze`), so duplicating them across the
    /// main-loop condition and the tail's lower bound is side-effect-free.
    /// The signed `/ width` truncation is load-bearing for the degenerate
    /// `hi < lo` span (module-level `## Degenerate runtime span`); the
    /// store form and the reduction accumulator share this one builder.
    pub(super) fn build_n_vec(
        &mut self,
        lanes: LaneSpan<'_>,
        ty: &HirType,
        width: i128,
        span: Span,
    ) -> HirExpr {
        let LaneSpan { lo, hi, inclusive } = lanes;
        let span_expr = self.arith(ArithOp::Sub, hi.clone(), lo.clone(), ty, span);
        let count = if inclusive {
            let one = self.int_lit(1, ty, span);
            self.arith(ArithOp::Add, span_expr, one, ty, span)
        } else {
            span_expr
        };
        let w_div = self.int_lit(width, ty, span);
        let chunks = self.arith(ArithOp::Div, count, w_div, ty, span);
        let w_mul = self.int_lit(width, ty, span);
        let aligned = self.arith(ArithOp::Mul, chunks, w_mul, ty, span);
        self.arith(ArithOp::Add, lo.clone(), aligned, ty, span)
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
    /// Mint the vector loop's own induction. The seed is the function's id
    /// counter, not `max(locals) + 1`: a `for-of` induction holds a
    /// `LocalId` but no `HirLocal`, so the table has holes and `max + 1`
    /// would alias one.
    pub(super) fn fresh_local(&mut self, ty: &HirType, span: Span) -> Option<LocalId> {
        let id = LocalId::new(self.next_local);
        self.next_local = self.next_local.checked_add(1)?;
        self.locals.push(HirLocal {
            id,
            name: AUTOVEC_IV_NAME.to_string(),
            ty: ty.clone(),
            span,
            ..HirLocal::default()
        });
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axle_common::SimdCapabilities;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::ArraySize;
    use axle_hir_core::vector::{VectorElem, VectorShape};
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::HirCallTarget;
    use axle_hir::program::NodeIdAllocator;

    use axle_sema_facts::int::bounded_slots::BoundedSlots;
    use axle_sema_kernel::pass::Changed;

    use super::*;

    fn span() -> Span {
        Span::dummy()
    }

    fn fresh_alloc() -> NodeIdAllocator {
        NodeIdAllocator::new(0)
    }

    fn i32_lit(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    fn local_expr(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn index_expr(receiver: HirExpr, idx: HirExpr) -> HirExpr {
        let elem_ty = receiver
            .ty
            .peel_indexable()
            .cloned()
            .unwrap_or(HirType::I32);
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            elem_ty,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn array_local(id: u32) -> HirExpr {
        // `i32[]` typed local — receiver for a same-index load.
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn make_vectorizer<'a>(
        ids: &'a mut NodeIdAllocator,
        locals: &'a mut Vec<HirLocal>,
    ) -> Vectorizer<'a> {
        seeded_vectorizer(ids, locals, 100)
    }

    /// A vectorizer whose id counter starts at `next_local` — the seed
    /// `run` takes from `HirFunction::next_local_id`.
    fn seeded_vectorizer<'a>(
        ids: &'a mut NodeIdAllocator,
        locals: &'a mut Vec<HirLocal>,
        next_local: u32,
    ) -> Vectorizer<'a> {
        Vectorizer {
            function: axle_hir_core::ids::FunctionId::new(0),
            ids,
            locals,
            // The `build_vec` tests build their receivers by hand and assert
            // lane-independent shapes, so no count is ever consulted.
            counts: HashMap::new(),
            slots: BoundedSlots::default(),
            next_local,
            // The `build_vec` tests assert lane-independent shapes; the
            // baseline keeps them pinned to the 128-bit `f32x4` context,
            // and its `has_fma: false` keeps multiply-add unfused unless a
            // test opts in.
            caps: SimdCapabilities::baseline(),
            fp_mode: FpMode::default(),
            rewrote: Changed::No,
        }
    }

    fn make_fma_vectorizer<'a>(
        ids: &'a mut NodeIdAllocator,
        locals: &'a mut Vec<HirLocal>,
        fp_mode: FpMode,
    ) -> Vectorizer<'a> {
        let mut caps = SimdCapabilities::baseline();
        caps.has_fma = true;
        Vectorizer {
            function: axle_hir_core::ids::FunctionId::new(0),
            ids,
            locals,
            counts: HashMap::new(),
            slots: BoundedSlots::default(),
            next_local: 100,
            caps,
            fp_mode,
            rewrote: Changed::No,
        }
    }

    fn f32x4_ctx(induction: LocalId, iv: LocalId) -> VecCtx {
        let shape = VectorShape::new(VectorElem::F32, 4);
        VecCtx {
            induction,
            iv,
            iv_ty: HirType::I32,
            elem_ty: HirType::F32,
            shape,
        }
    }

    fn i32x4_ctx(induction: LocalId, iv: LocalId) -> VecCtx {
        let shape = VectorShape::new(VectorElem::I32, 4);
        VecCtx {
            induction,
            iv,
            iv_ty: HirType::I32,
            elem_ty: HirType::I32,
            shape,
        }
    }

    // ── build_vec: same-index load accepts ──────────────────────────

    #[test]
    fn test_build_vec_same_index_load_returns_some() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let induction = LocalId::new(0);
        let iv = LocalId::new(1);
        let ctx = i32x4_ctx(induction, iv);
        // `arr[induction]` — same-index load, should vectorise.
        let recv = array_local(10);
        let idx = local_expr(0, HirType::I32);
        let expr = index_expr(recv, idx);
        assert!(
            v.build_vec(&expr, &ctx).is_some(),
            "same-index load must vectorise"
        );
    }

    // ── build_vec: shifted index rejects ────────────────────────────

    #[test]
    fn test_build_vec_shifted_index_returns_none() {
        // `arr[induction + 1]` — shifted index, must be rejected (loop-carried dep).
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let induction = LocalId::new(0);
        let iv = LocalId::new(1);
        let ctx = i32x4_ctx(induction, iv);
        let recv = array_local(10);
        // idx = induction + 1 (not a bare induction read).
        let ind_ref = local_expr(0, HirType::I32);
        let shifted = HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(ind_ref),
                rhs: Box::new(i32_lit(1)),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        );
        let expr = index_expr(recv, shifted);
        assert!(
            v.build_vec(&expr, &ctx).is_none(),
            "shifted index must not vectorise (loop-carried dependence)"
        );
    }

    // ── build_vec: foreign index rejects ────────────────────────────

    #[test]
    fn test_build_vec_foreign_index_returns_none() {
        // `arr[j]` where j != induction — must be rejected.
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let induction = LocalId::new(0);
        let iv = LocalId::new(1);
        let ctx = i32x4_ctx(induction, iv);
        let recv = array_local(10);
        // idx = local(5) — a different variable.
        let foreign_idx = local_expr(5, HirType::I32);
        let expr = index_expr(recv, foreign_idx);
        assert!(
            v.build_vec(&expr, &ctx).is_none(),
            "foreign index must not vectorise"
        );
    }

    // ── build_vec: induction used as a value rejects ─────────────────

    #[test]
    fn test_build_vec_induction_as_value_returns_none() {
        // `d[i] = i` — induction used as a *value* (not as an index), must reject.
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let induction = LocalId::new(0);
        let iv = LocalId::new(1);
        let ctx = i32x4_ctx(induction, iv);
        // The RHS is just `Local(induction)` with elem_ty I32 — rejected because
        // *id == ctx.induction*.
        let rhs = local_expr(0, HirType::I32);
        assert!(
            v.build_vec(&rhs, &ctx).is_none(),
            "induction used as a value must not vectorise"
        );
    }

    // ── build_vec: AXPY contracts into one FMA ──────────────────────

    /// `f32[]` typed local — receiver for a same-index float load.
    fn f32_array_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::Array {
                elem: Box::new(HirType::F32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn f32_arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::F32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::F32,
                exactness: Default::default(),
            }),
        )
    }

    /// `a * s1[i] + s2[i]` — the AXPY shape, with the product on either
    /// side of the `+`.
    fn axpy_expr(induction: LocalId, product_first: bool) -> HirExpr {
        let s1 = index_expr(f32_array_local(10), local_expr(induction.0, HirType::I32));
        let s2 = index_expr(f32_array_local(11), local_expr(induction.0, HirType::I32));
        let a = local_expr(5, HirType::F32);
        let product = f32_arith(ArithOp::Mul, a, s1);
        if product_first {
            f32_arith(ArithOp::Add, product, s2)
        } else {
            f32_arith(ArithOp::Add, s2, product)
        }
    }

    fn is_fma_call(e: &HirExpr) -> bool {
        matches!(
            &e.kind,
            HirExprKind::Call(c)
                if matches!(
                    c.target,
                    HirCallTarget::VectorBuiltin { op: VectorOp::Fma, .. }
                ) && c.args.len() == 3
        )
    }

    #[test]
    fn test_build_vec_contracts_axpy_into_one_fma() {
        for product_first in [true, false] {
            let mut ids = fresh_alloc();
            let mut locals = vec![];
            let mut v = make_fma_vectorizer(&mut ids, &mut locals, FpMode::Contract);
            let induction = LocalId::new(0);
            let ctx = f32x4_ctx(induction, LocalId::new(1));
            let expr = axpy_expr(induction, product_first);
            let built = v.build_vec(&expr, &ctx).expect("AXPY vectorises");
            assert!(
                is_fma_call(&built.expr),
                "expected one Fma call, got {:?}",
                built.expr.kind
            );
        }
    }

    /// `FpMode::Strict` forbids contraction: the fused form rounds once,
    /// the separate multiply and add round twice.
    #[test]
    fn test_build_vec_keeps_axpy_unfused_under_strict_fp() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_fma_vectorizer(&mut ids, &mut locals, FpMode::Strict);
        let induction = LocalId::new(0);
        let ctx = f32x4_ctx(induction, LocalId::new(1));
        let expr = axpy_expr(induction, true);
        let built = v.build_vec(&expr, &ctx).expect("AXPY still vectorises");
        assert!(matches!(built.expr.kind, HirExprKind::ArithBinary(_)));
    }

    /// A host without an FMA unit keeps the two-op form.
    #[test]
    fn test_build_vec_keeps_axpy_unfused_without_an_fma_unit() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let induction = LocalId::new(0);
        let ctx = f32x4_ctx(induction, LocalId::new(1));
        let expr = axpy_expr(induction, true);
        let built = v.build_vec(&expr, &ctx).expect("AXPY still vectorises");
        assert!(matches!(built.expr.kind, HirExprKind::ArithBinary(_)));
    }

    /// `Fma` is float-only: an integer multiply-add keeps `Mul` + `Add`.
    #[test]
    fn test_build_vec_does_not_fuse_an_integer_multiply_add() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_fma_vectorizer(&mut ids, &mut locals, FpMode::Contract);
        let induction = LocalId::new(0);
        let ctx = i32x4_ctx(induction, LocalId::new(1));
        let load = index_expr(array_local(10), local_expr(0, HirType::I32));
        let product = i32_arith(ArithOp::Mul, load, i32_lit(3));
        let sum = i32_arith(ArithOp::Add, product, i32_lit(1));
        let built = v.build_vec(&sum, &ctx).expect("integer map vectorises");
        assert!(matches!(built.expr.kind, HirExprKind::ArithBinary(_)));
    }

    // ── build_vec: safe-literal Div and integer negation ─────────────

    fn i32_arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: axle_hir_core::verdict::OverflowSafety::of(
                    axle_hir_core::verdict::ArithOverflow::Wrapping,
                ),
            }),
        )
    }

    /// `s[i] / 8` — a literal divisor no lane can trap on.
    #[test]
    fn test_build_vec_accepts_div_by_a_safe_literal() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let ctx = i32x4_ctx(LocalId::new(0), LocalId::new(1));
        let load = index_expr(array_local(10), local_expr(0, HirType::I32));
        let div = i32_arith(ArithOp::Div, load, i32_lit(8));
        let built = v.build_vec(&div, &ctx).expect("safe literal divisor");
        assert!(matches!(built.expr.kind, HirExprKind::ArithBinary(_)));
    }

    /// `/ 0` aborts, and `/ -1` overflows at `INT_MIN`.
    #[test]
    fn test_build_vec_rejects_div_by_zero_or_minus_one() {
        for divisor in [0, -1] {
            let mut ids = fresh_alloc();
            let mut locals = vec![];
            let mut v = make_vectorizer(&mut ids, &mut locals);
            let ctx = i32x4_ctx(LocalId::new(0), LocalId::new(1));
            let load = index_expr(array_local(10), local_expr(0, HirType::I32));
            let div = i32_arith(ArithOp::Div, load, i32_lit(divisor));
            assert!(
                v.build_vec(&div, &ctx).is_none(),
                "`/ {divisor}` can trap and must stay scalar"
            );
        }
    }

    /// A runtime divisor keeps the loop scalar: the vector guard aborts on
    /// a whole chunk, changing which stores already happened.
    #[test]
    fn test_build_vec_rejects_div_by_a_runtime_value() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let ctx = i32x4_ctx(LocalId::new(0), LocalId::new(1));
        let load = index_expr(array_local(10), local_expr(0, HirType::I32));
        let div = i32_arith(ArithOp::Div, load, local_expr(7, HirType::I32));
        assert!(v.build_vec(&div, &ctx).is_none());
    }

    /// A float division follows IEEE-754 and has no guard to abort in, so a
    /// runtime divisor vectorises where the integer one stays scalar.
    #[test]
    fn test_build_vec_accepts_float_div_by_a_runtime_value() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let ctx = f32x4_ctx(LocalId::new(0), LocalId::new(1));
        let load = index_expr(f32_array_local(10), local_expr(0, HirType::I32));
        let div = f32_arith(ArithOp::Div, load, local_expr(7, HirType::F32));
        let built = v.build_vec(&div, &ctx).expect("float division cannot trap");
        assert!(matches!(built.expr.kind, HirExprKind::ArithBinary(_)));
    }

    fn neg_of(operand: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            ty,
            HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
                exactness: Default::default(),
                op: axle_hir_core::ops::UnaryOp::Neg,
                operand: Box::new(operand),
            }),
        )
    }

    /// `-s[i]` on integer lanes stays scalar: negation is a checked operation
    /// and a vector instruction cannot report the lane that overflowed.
    #[test]
    fn test_build_vec_leaves_integer_negation_scalar() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let ctx = i32x4_ctx(LocalId::new(0), LocalId::new(1));
        let load = index_expr(array_local(10), local_expr(0, HirType::I32));
        assert!(v.build_vec(&neg_of(load, HirType::I32), &ctx).is_none());
    }

    /// An exact sum no analysis proved in range keeps its trap, so it stays
    /// scalar; the same sum written to wrap, or proven to fit, vectorises.
    #[test]
    #[ignore = "guards PlainOverflow::Traps; the plain operator wraps"]
    fn test_build_vec_refuses_an_unproven_exact_sum() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let ctx = i32x4_ctx(LocalId::new(0), LocalId::new(1));
        let load = || index_expr(array_local(10), local_expr(0, HirType::I32));
        let mut sum = i32_arith(ArithOp::Add, load(), load());
        let set_exactness = |sum: &mut HirExpr, safety: axle_hir_core::verdict::OverflowSafety| {
            if let HirExprKind::ArithBinary(ab) = &mut sum.kind {
                ab.exactness = safety;
            }
        };
        set_exactness(&mut sum, axle_hir_core::verdict::OverflowSafety::default());
        assert!(v.build_vec(&sum, &ctx).is_none());
        set_exactness(
            &mut sum,
            axle_hir_core::verdict::OverflowSafety::of(
                axle_hir_core::verdict::ArithOverflow::Wrapping,
            ),
        );
        assert!(v.build_vec(&sum, &ctx).is_some());
        let mut proven = axle_hir_core::verdict::OverflowSafety::default();
        proven.set_fit(axle_hir_core::stamp::Stamped::new(
            axle_hir_core::verdict::ArithFit::Proven,
            axle_hir_core::stamp::PassId::ArithFit,
            axle_hir_core::stamp::Reason::OperandsFitTheWindow,
        ));
        set_exactness(&mut sum, proven);
        assert!(v.build_vec(&sum, &ctx).is_some());
    }

    /// Float negation is not `0.0 - x`: they differ at `x = +0.0`, which
    /// IEEE distinguishes from `-0.0`. It stays scalar.
    #[test]
    fn test_build_vec_leaves_float_negation_scalar() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let ctx = f32x4_ctx(LocalId::new(0), LocalId::new(1));
        let load = index_expr(f32_array_local(10), local_expr(0, HirType::I32));
        assert!(v.build_vec(&neg_of(load, HirType::F32), &ctx).is_none());
    }

    // ── build_vec: Add/Sub/Mul accept ───────────────────────────────

    #[test]
    fn test_build_vec_add_sub_mul_accepted() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let induction = LocalId::new(0);
        let iv = LocalId::new(1);
        let ctx = i32x4_ctx(induction, iv);
        for op in [ArithOp::Add, ArithOp::Sub, ArithOp::Mul] {
            let recv = array_local(10);
            let idx = local_expr(0, HirType::I32);
            let load = index_expr(recv, idx);
            let rhs_recv = array_local(11);
            let rhs_idx = local_expr(0, HirType::I32);
            let rhs_load = index_expr(rhs_recv, rhs_idx);
            let bin = HirExpr::new(
                HirNodeId::new(0),
                span(),
                HirType::I32,
                HirExprKind::ArithBinary(HirArithBinary {
                    div: Default::default(),
                    signedness: ScalarSignedness::default(),
                    op,
                    lhs: Box::new(load),
                    rhs: Box::new(rhs_load),
                    unified_ty: HirType::I32,
                    exactness: axle_hir_core::verdict::OverflowSafety::of(
                        axle_hir_core::verdict::ArithOverflow::Wrapping,
                    ),
                }),
            );
            assert!(
                v.build_vec(&bin, &ctx).is_some(),
                "{op:?} of same-index loads should vectorise"
            );
        }
    }

    // ── index receivers reported by the rebuild ──────────────────────

    /// The bounds proof runs over exactly the buffers the rebuild loads
    /// from. Every shape `build_vec` admits must therefore report its
    /// receivers: a shape that reported none would be vectorised with an
    /// `Elided` load whose source was never proven in range — a silent
    /// heap over-read.
    #[test]
    fn test_build_vec_reports_every_index_receiver_it_consumed() {
        let ctx_of = i32x4_ctx;
        let induction = LocalId::new(0);
        let load = || index_expr(array_local(10), local_expr(0, HirType::I32));
        let other = || index_expr(array_local(11), local_expr(0, HirType::I32));
        let cases: Vec<(&str, HirExpr, usize)> = vec![
            ("bare load", load(), 1),
            ("splat leaf", i32_lit(3), 0),
            ("zip map", i32_arith(ArithOp::Add, load(), other()), 2),
            (
                "div by literal",
                i32_arith(ArithOp::Div, load(), i32_lit(8)),
                1,
            ),
            (
                "nested zip map",
                i32_arith(
                    ArithOp::Add,
                    i32_arith(ArithOp::Mul, load(), other()),
                    load(),
                ),
                3,
            ),
        ];
        for (label, expr, expected) in cases {
            let mut ids = fresh_alloc();
            let mut locals = vec![];
            let mut v = make_vectorizer(&mut ids, &mut locals);
            let built = v
                .build_vec(&expr, &ctx_of(induction, LocalId::new(1)))
                .unwrap_or_else(|| panic!("{label} must vectorise"));
            assert_eq!(
                built.buffers.len(),
                expected,
                "{label}: every buffer the rebuild loads must reach the bounds proof"
            );
        }
    }

    /// The FMA contraction reads three sub-expressions; all three feed the
    /// receiver list, so `a*s1[i] + s2[i]` proves both sources.
    #[test]
    fn test_build_vec_fma_reports_both_source_receivers() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_fma_vectorizer(&mut ids, &mut locals, FpMode::Contract);
        let induction = LocalId::new(0);
        let ctx = f32x4_ctx(induction, LocalId::new(1));
        let expr = axpy_expr(induction, true);
        let built = v.build_vec(&expr, &ctx).expect("AXPY vectorises");
        assert!(is_fma_call(&built.expr));
        assert_eq!(built.buffers.len(), 2);
    }

    // ── fresh_local ──────────────────────────────────────────────────

    /// `fresh_local` mints from the function's id counter, not from
    /// `max(locals) + 1`. The counter knows the ids that carry no
    /// `HirLocal` — the `for-of` inductions — so a temporary can never
    /// alias a live one. Here the table stops at 5 while the counter says
    /// 9, because ids 6..8 belong to inductions.
    #[test]
    fn test_fresh_local_mints_from_the_function_counter_not_the_table_max() {
        let mut ids = fresh_alloc();
        let mut locals = vec![
            HirLocal {
                id: LocalId::new(0),
                ..HirLocal::default()
            },
            HirLocal {
                id: LocalId::new(5),
                ..HirLocal::default()
            },
        ];
        let mut v = seeded_vectorizer(&mut ids, &mut locals, 9);
        assert_eq!(v.fresh_local(&HirType::I32, span()), Some(LocalId::new(9)));
        assert_eq!(v.fresh_local(&HirType::I32, span()), Some(LocalId::new(10)));
    }

    #[test]
    fn test_fresh_local_on_a_zero_seed_returns_zero() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = seeded_vectorizer(&mut ids, &mut locals, 0);
        assert_eq!(v.fresh_local(&HirType::I32, span()), Some(LocalId::new(0)));
    }

    #[test]
    fn test_fresh_local_saturated_id_space_returns_none() {
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = seeded_vectorizer(&mut ids, &mut locals, u32::MAX);
        assert!(
            v.fresh_local(&HirType::I32, span()).is_none(),
            "saturated u32 id space must return None, never alias"
        );
    }

    // ── elem type mismatch rejects ───────────────────────────────────

    #[test]
    fn test_build_vec_elem_type_mismatch_returns_none() {
        // ctx.elem_ty = F32, but the load receiver is i32[] — mismatch.
        let mut ids = fresh_alloc();
        let mut locals = vec![];
        let mut v = make_vectorizer(&mut ids, &mut locals);
        let induction = LocalId::new(0);
        let iv = LocalId::new(1);
        let ctx = f32x4_ctx(induction, iv);
        // receiver typed `i32[]` but ctx expects `f32`.
        let recv = array_local(10); // array_local gives `i32[]`
        let idx = local_expr(0, HirType::I32);
        let expr = index_expr(recv, idx);
        assert!(
            v.build_vec(&expr, &ctx).is_none(),
            "elem type mismatch (i32 src vs f32 ctx) must not vectorise"
        );
    }
}
