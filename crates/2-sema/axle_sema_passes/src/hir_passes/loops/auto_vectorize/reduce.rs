//! Auto-vectorisation of integer accumulator reductions.
//!
//! The second form [`super`] recognises: a scalar
//! `for i of lo..hi { acc = acc + <expr in s_k[i]> }` folding a same-index
//! element-wise addend into a scalar accumulator local, rewritten to a vector
//! accumulator plus a seeded scalar tail — `vacc` starts at the additive identity
//! `0`, the fold runs before the tail, and the tail continues accumulating from the
//! partial sum the fold left in `acc`.
//!
//! The split **reassociates** the additions. For two's-complement integers `+` is
//! associative and commutative, so the result is bit-exact regardless of the
//! enclosing [`axle_hir_core::verdict::FpMode`] — an integer accumulator always vectorises. For
//! floats the rounding differs, so it is legal only under
//! [`axle_hir_core::verdict::FpMode::Fast`] (the opt-in that also permits reassociation on the
//! scalar path); [`axle_hir_core::verdict::FpMode::Contract`] and [`axle_hir_core::verdict::FpMode::Strict`]
//! leave a float accumulator reduction scalar. Any op other than `+` (`Product`,
//! `Sub`, …) leaves the loop scalar regardless of element type or `FpMode`.
//!
//! Bounds-guard preservation, the degenerate `hi < lo` neutralisation and the
//! `HirNodeId` duplication contract are as documented in [`super`]: this form emits
//! `Elided` source loads, shares [`Vectorizer::build_n_vec`], and clones only
//! `Local | Param | IntLiteral` bounds and the original body.
//!
//! The scalar tail covers `n_vec..hi` — the iterations the vector width did not
//! divide — so no element is dropped when the trip count is not a multiple of the
//! lane count.
//!
//! The accumulator is not one of the bounds. The fold writes it before the
//! residual is built, and the residual re-reads both bounds to size itself, so a
//! bound naming the accumulator would take the folded sum as its limit; such a
//! loop stays scalar ([`Blocker::BoundNotLoopInvariant`]).

use axle_common::Mutability;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, CmpOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
use axle_hir_core::verdict::{FpMode, RangeSignedness};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirCmpBinary, HirExpr, HirExprKind, HirLValue, HirRangeBinary};
use axle_hir::stmt::{
    HirBlock, HirForLoopStmt, HirForOfStmt, HirForPattern, HirStmt, HirStmtKind, HirVariableDecl,
};

use axle_sema_decisions::Blocker;

use crate::hir_passes::loops::auto_vectorize::bounds::{owed_prechecks, LaneSpan, OwedPrecheck};
use crate::hir_passes::loops::auto_vectorize::emit::AUTOVEC_IV_NAME;
use crate::hir_passes::loops::auto_vectorize::legality::{is_pure_bound, select_lanes};
use crate::hir_passes::loops::auto_vectorize::refusal::{
    ACCUMULATOR_IS_A_LOOP_BOUND, ACCUMULATOR_NOT_A_LOCAL, ACCUMULATOR_OPERATOR_NOT_PLUS,
    ADDEND_NOT_A_SAME_INDEX_REBUILD, ADDEND_READS_ACCUMULATOR, ASSIGNMENT_VALUE_NOT_ARITHMETIC,
    BODY_NOT_SINGLE_ACCUMULATOR_ASSIGN, BOUND_NOT_PURE, CHECKED_SUM_CANNOT_FOLD_IN_LANES,
    EXACTLY_ONE_OPERAND_READS_ACCUMULATOR, FLOAT_SUM_REASSOCIATES_WITHOUT_FAST, NOT_A_FOR_OF_RANGE,
    NOT_A_RANGE, NO_COUNTER_TYPE_ON_RANGE, NO_LANE_WIDTH_FILLS_TRIP_COUNT,
    NO_VECTOR_LANE_FOR_ELEMENT, PATTERN_DESTRUCTURES_ITERATION, PRECHECK_BOUNDS_ABOVE_ONLY,
};
use crate::hir_passes::loops::auto_vectorize::{
    exhausted, shape_refusal, Refusal, VecCtx, Vectorizer,
};

/// One vectorisable integer reduction, fully classified: the induction and
/// its bounds, the scalar accumulator local, the per-iteration addend, the
/// lane shape, and the original scalar body (reused verbatim for the tail).
pub(super) struct ReducePlan {
    induction: LocalId,
    iv_ty: HirType,
    lo: HirExpr,
    hi: HirExpr,
    inclusive: bool,
    range_signedness: RangeSignedness,
    /// The scalar accumulator local written by `acc = acc + addend`.
    acc: LocalId,
    /// The accumulator's scalar type — also the vector element type.
    elem_ty: HirType,
    /// The non-accumulator operand of the `+`, vectorised into the lanes.
    addend: HirExpr,
    shape: VectorShape,
    /// The guards the vector main loop restates as prechecks.
    prechecks: Vec<OwedPrecheck>,
    body: HirBlock,
    span: axle_diagnostics::Span,
}

impl ReducePlan {
    /// The span the vector main loop covers.
    fn lane_span(&self) -> LaneSpan<'_> {
        LaneSpan {
            lo: &self.lo,
            hi: &self.hi,
            inclusive: self.inclusive,
        }
    }
}

impl Vectorizer<'_> {
    /// Legality + classification for the reduction form. Returns a
    /// [`ReducePlan`] only for a body `acc = acc + <vectorisable addend>`
    /// over an integer accumulator, with pure bounds that do not name the
    /// accumulator, and every source load provably in bounds.
    pub(super) fn analyze_reduction(&mut self, stmt: &HirStmt) -> Result<ReducePlan, Refusal> {
        let HirStmtKind::ForOf(HirForOfStmt {
            pattern,
            iterable,
            body,
            ..
        }) = &stmt.kind
        else {
            return Err(shape_refusal(NOT_A_FOR_OF_RANGE));
        };
        let induction = match pattern {
            HirForPattern::Identifier(id) => *id,
            HirForPattern::Destructure(_) => {
                return Err(Refusal {
                    blocker: Blocker::LoopNamesNoInduction,
                    detail: PATTERN_DESTRUCTURES_ITERATION,
                })
            }
        };
        let HirExprKind::RangeBinary(range) = &iterable.kind else {
            return Err(shape_refusal(NOT_A_RANGE));
        };
        if !is_pure_bound(&range.lo) || !is_pure_bound(&range.hi) {
            return Err(shape_refusal(BOUND_NOT_PURE));
        }
        // The counter type is the element the range wraps.
        let HirType::Range(iv_ty) = &iterable.ty else {
            return Err(shape_refusal(NO_COUNTER_TYPE_ON_RANGE));
        };
        let iv_ty = (**iv_ty).clone();
        // Single `acc = acc + addend` body with a scalar accumulator local.
        let assign = body
            .single_assign()
            .ok_or(shape_refusal(BODY_NOT_SINGLE_ACCUMULATOR_ASSIGN))?;
        let HirLValue::Local(acc) = &assign.target else {
            return Err(shape_refusal(ACCUMULATOR_NOT_A_LOCAL));
        };
        let acc = *acc;
        // The residual re-reads the bounds after the fold writes `acc` (module doc).
        if LaneSpan::of_range(range).reads_binding(acc) {
            return Err(Refusal {
                blocker: Blocker::BoundNotLoopInvariant,
                detail: ACCUMULATOR_IS_A_LOOP_BOUND,
            });
        }
        // `Add` only — the cross-lane fold reassociates the sum, exact for
        // integers unconditionally, legal for floats only under the
        // enclosing function's own `FpMode::Fast` opt-in.
        let HirExprKind::ArithBinary(add) = &assign.value.kind else {
            return Err(shape_refusal(ASSIGNMENT_VALUE_NOT_ARITHMETIC));
        };
        if !matches!(add.op, ArithOp::Add) {
            return Err(shape_refusal(ACCUMULATOR_OPERATOR_NOT_PLUS));
        }
        if add.unified_ty.is_float() && self.fp_mode != FpMode::Fast {
            return Err(shape_refusal(FLOAT_SUM_REASSOCIATES_WITHOUT_FAST));
        }
        if !add.is_modular_safe() {
            return Err(shape_refusal(CHECKED_SUM_CANNOT_FOLD_IN_LANES));
        }
        // Exactly one operand is a bare read of the accumulator; the other
        // is the per-iteration addend fed into the vector accumulator.
        let addend = match (add.lhs.is_local(acc), add.rhs.is_local(acc)) {
            (true, false) => add.rhs.as_ref(),
            (false, true) => add.lhs.as_ref(),
            _ => return Err(shape_refusal(EXACTLY_ONE_OPERAND_READS_ACCUMULATOR)),
        };
        // The addend must not itself read `acc`: `build_vec` would splat a
        // bare local as loop-invariant, but the accumulator changes each
        // iteration, so a hidden `acc` read is unsound.
        if expr_reads_local(addend, acc) {
            return Err(shape_refusal(ADDEND_READS_ACCUMULATOR));
        }
        let elem_ty = add.unified_ty.clone();
        let elem =
            VectorElem::from_hir_type(&elem_ty).ok_or(shape_refusal(NO_VECTOR_LANE_FOR_ELEMENT))?;
        if elem.is_float() && self.fp_mode != FpMode::Fast {
            return Err(shape_refusal(FLOAT_SUM_REASSOCIATES_WITHOUT_FAST));
        }
        let lanes =
            select_lanes(self.lane_target(), elem, LaneSpan::of_range(range)).ok_or(Refusal {
                blocker: Blocker::TripCountBelowVectorFloor,
                detail: NO_LANE_WIDTH_FILLS_TRIP_COUNT,
            })?;
        let shape = VectorShape::new(elem, lanes);
        // Verify the addend vectorises into `Vec<elem, lanes>`. `iv ==
        // induction` is a discardable placeholder — only the `Some`/`None`
        // verdict matters (see the store-form `analyze`).
        let check_ctx = VecCtx {
            induction,
            iv: induction,
            iv_ty: iv_ty.clone(),
            elem_ty: elem_ty.clone(),
            shape,
        };
        let build = self
            .build_vec(addend, &check_ctx)
            .ok_or(shape_refusal(ADDEND_NOT_A_SAME_INDEX_REBUILD))?;
        // The buffers are the ones the rebuild actually read, so no admitted
        // shape can bypass the rule.
        let prechecks = owed_prechecks(&build.buffers, LaneSpan::of_range(range), &self.counts)
            .ok_or(Refusal {
                blocker: Blocker::LoopStartNotANonNegativeLiteral,
                detail: PRECHECK_BOUNDS_ABOVE_ONLY,
            })?;
        Ok(ReducePlan {
            induction,
            iv_ty,
            lo: (*range.lo).clone(),
            hi: (*range.hi).clone(),
            inclusive: range.inclusive,
            range_signedness: range.signedness,
            acc,
            elem_ty,
            addend: addend.clone(),
            shape,
            prechecks,
            body: body.clone(),
            span: stmt.span,
        })
    }

    /// Build `Block{ vacc init ; vector main loop ; horizontal fold ;
    /// scalar tail }` replacing the original reduction `for`. A refusal (loop
    /// left scalar) if the addend can't be rebuilt — `analyze_reduction`
    /// already proved it can, so this is a belt-and-braces fallback that
    /// rolls back any minted local rather than panicking.
    pub(super) fn emit_reduction(&mut self, plan: ReducePlan) -> Result<HirStmt, Refusal> {
        let span = plan.span;
        let width = plan.shape.lanes as i128;
        let vec_ty = plan.shape.vec();

        // The vector loop's own scalar induction.
        let iv = self.fresh_local(&plan.iv_ty, span).ok_or(exhausted())?;
        let ctx = VecCtx {
            induction: plan.induction,
            iv,
            iv_ty: plan.iv_ty.clone(),
            elem_ty: plan.shape.elem.to_hir_type(),
            shape: plan.shape,
        };
        let vec_addend = match self.build_vec(&plan.addend, &ctx) {
            Some(v) => v.expr,
            None => {
                self.locals.pop();
                self.next_local -= 1;
                return Err(shape_refusal(ADDEND_NOT_A_SAME_INDEX_REBUILD));
            }
        };
        // The vector accumulator, seeded to the additive identity below.
        let vacc = match self.fresh_local(&vec_ty, span) {
            Some(id) => id,
            None => {
                self.locals.pop();
                self.next_local -= 1;
                return Err(exhausted());
            }
        };

        let vacc_init = self.reduce_vacc_init(vacc, plan.shape, &vec_ty, span);
        let main = self.reduce_main(&plan, vacc, iv, vec_addend, width);
        let fold = self.reduce_fold(&plan, vacc, &vec_ty);
        let mut stmts = vec![vacc_init, main, fold];
        if let Some(tail) = self.reduce_tail(&plan, width) {
            stmts.push(tail);
        }
        Ok(HirStmt::new(
            HirStmtKind::Block(HirBlock::new(stmts, span)),
            span,
        ))
    }

    /// `let vacc = splat(0)` — the vector accumulator at the additive
    /// identity, so folding it into `acc` contributes nothing spurious.
    /// The literal kind follows the lane element: an integer identity for
    /// an integer shape, a float identity (`0.0`) for the `FpMode::Fast`
    /// float-reduction shape — codegen's `IntLiteral` lowering rejects a
    /// float-typed node, so the kinds must not be mixed.
    fn reduce_vacc_init(
        &mut self,
        vacc: LocalId,
        shape: VectorShape,
        vec_ty: &HirType,
        span: axle_diagnostics::Span,
    ) -> HirStmt {
        let elem_ty = shape.elem.to_hir_type();
        let zero = if shape.elem.is_float() {
            self.float_lit(0.0, &elem_ty, span)
        } else {
            self.int_lit(0, &elem_ty, span)
        };
        let splat = self.vector_call(shape, VectorOp::Splat, vec![zero], span);
        decl(vacc, vec_ty.clone(), splat, span)
    }

    /// `for (iv = lo; iv < n_vec; iv += width) { vacc = vacc + <vec addend> }`.
    fn reduce_main(
        &mut self,
        plan: &ReducePlan,
        vacc: LocalId,
        iv: LocalId,
        vec_addend: HirExpr,
        width: i128,
    ) -> HirStmt {
        let span = plan.span;
        let ty = plan.iv_ty.clone();
        let vec_ty = plan.shape.vec();

        let init = decl(iv, ty.clone(), plan.lo.clone(), span);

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

        let iv_ref2 = self.local_ref(iv, &ty, span);
        let w = self.int_lit(width, &ty, span);
        let step = self.arith(ArithOp::Add, iv_ref2, w, &ty, span);
        let update = self.assign_local(iv, step, span);

        // Each owed guard, restated against the end of the span the lanes
        // cover (`super::bounds`).
        let mut bounds_prechecks = Vec::with_capacity(plan.prechecks.len());
        for owed in &plan.prechecks {
            let end = self.build_n_vec(plan.lane_span(), &ty, width, span);
            bounds_prechecks.push(owed.against(end, &mut |v| self.int_lit(v, &ty, span)));
        }

        let vacc_ref = self.local_ref(vacc, &vec_ty, span);
        let acc = self.arith(ArithOp::Add, vacc_ref, vec_addend, &vec_ty, span);
        let store = self.assign_local(vacc, acc, span);
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(store), span)],
            span,
        );
        HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: Some(Box::new(init)),
                condition: Some(cond),
                update: Some(update),
                body,
                meta: Default::default(),
                bounds_prechecks,
            }),
            span,
        )
    }

    /// `acc = acc + vacc.sum()` — fold the vector partial sums into the
    /// scalar accumulator via the horizontal reduce-add (integer lanes).
    fn reduce_fold(&mut self, plan: &ReducePlan, vacc: LocalId, vec_ty: &HirType) -> HirStmt {
        let span = plan.span;
        let vacc_ref = self.local_ref(vacc, vec_ty, span);
        let horizontal = self.vector_call(plan.shape, VectorOp::Sum, vec![vacc_ref], span);
        let acc_ref = self.local_ref(plan.acc, &plan.elem_ty, span);
        let added = self.arith(ArithOp::Add, acc_ref, horizontal, &plan.elem_ty, span);
        let assign = self.assign_local(plan.acc, added, span);
        HirStmt::new(HirStmtKind::Expression(assign), span)
    }

    /// `for i of n_vec..hi { <original body> }` — the remainder the vector
    /// loop didn't cover, reusing the original scalar body and induction.
    /// Seeded: `acc` already holds the vector partial sum, so the tail
    /// continues accumulating from it.
    ///
    /// `None` when the remainder provably cannot run — same test, same
    /// reason, as the element-wise store form's
    /// [`super::emit::Vectorizer::emit_scalar_tail`]. Dropping it here is
    /// sound for the *seeded* tail too: `fold` has already added the vector
    /// partials into `acc`, and an empty residual adds nothing more.
    fn reduce_tail(&mut self, plan: &ReducePlan, width: i128) -> Option<HirStmt> {
        if plan.lane_span().tail_is_statically_empty(plan.shape.lanes) {
            return None;
        }
        let span = plan.span;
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
}

/// `let <local>: <ty> = <init>;` binding a synthesised reduction local.
fn decl(local: LocalId, ty: HirType, init: HirExpr, span: axle_diagnostics::Span) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: AUTOVEC_IV_NAME.to_string(),
            ty,
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        span,
    )
}

/// `true` when `target` is read anywhere in `e`, over the positions
/// `build_vec` admits (pure-arith operands plus the read halves of an
/// `Index`). Any shape `build_vec` rejects is irrelevant — the loop is
/// left scalar regardless — so this covers every reachable read.
fn expr_reads_local(e: &HirExpr, target: LocalId) -> bool {
    if matches!(&e.kind, HirExprKind::Local(l) if *l == target) {
        return true;
    }
    match e.trivial_leaf_children() {
        Some(children) => children.iter().any(|c| expr_reads_local(c, target)),
        None => match &e.kind {
            HirExprKind::Index(ix) => {
                expr_reads_local(&ix.receiver, target) || expr_reads_local(&ix.idx, target)
            }
            _ => false,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axle_common::SimdCapabilities;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::ArraySize;
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_sema_decisions::Outcome;

    use axle_hir::expr::{HirArithBinary, HirAssignExpr, HirIndexExpr};
    use axle_hir::program::NodeIdAllocator;

    use axle_sema_facts::int::bounded_slots::BoundedSlots;
    use axle_sema_kernel::pass::Changed;

    use super::*;

    fn span() -> Span {
        Span::dummy()
    }

    fn seeded<'a>(
        ids: &'a mut NodeIdAllocator,
        locals: &'a mut Vec<axle_hir::program::HirLocal>,
    ) -> Vectorizer<'a> {
        seeded_with_fp_mode(ids, locals, FpMode::default())
    }

    fn seeded_with_fp_mode<'a>(
        ids: &'a mut NodeIdAllocator,
        locals: &'a mut Vec<axle_hir::program::HirLocal>,
        fp_mode: FpMode,
    ) -> Vectorizer<'a> {
        Vectorizer {
            function: axle_hir_core::ids::FunctionId::new(0),
            ids,
            locals,
            // Hand-built receivers with no `HirLocal` table behind them, so no
            // count is ever consulted.
            counts: HashMap::new(),
            slots: BoundedSlots::default(),
            next_local: 100,
            caps: SimdCapabilities::baseline(),
            fp_mode,
            rewrote: Changed::No,
        }
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn array_local(id: u32, elem: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::Array {
                elem: Box::new(elem),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn load(arr: u32, induction: u32, elem: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            elem.clone(),
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(array_local(arr, elem)),
                idx: Box::new(local(induction, HirType::I32)),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            span(),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                exactness: axle_hir_core::verdict::OverflowSafety::of(
                    axle_hir_core::verdict::ArithOverflow::Wrapping,
                ),
            }),
        )
    }

    /// `for i of 0..64 { acc = acc <op> arr[i] }` with element type `elem`.
    /// 64 divides every lane count the pass can pick, so this fixture has
    /// **no** residual — use [`reduction_loop_to`] when the tail is the
    /// subject.
    fn reduction_loop(op: ArithOp, elem: HirType) -> HirStmt {
        reduction_loop_to(op, elem, 64)
    }

    /// `for i of 0..hi { acc = acc <op> arr[i] }` — `hi` chosen by the
    /// caller so a test can pick a span the vector width covers exactly
    /// (no residual) or one that leaves a remainder.
    fn reduction_loop_to(op: ArithOp, elem: HirType, hi: i128) -> HirStmt {
        let acc = 5;
        let value = arith(
            op,
            local(acc, elem.clone()),
            load(10, 0, elem.clone()),
            elem,
        );
        let assign = HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(acc)),
                value: Box::new(value),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), span())],
            span(),
        );
        let range = HirRangeBinary {
            inclusive: false,
            lo: Box::new(HirExpr::new(
                HirNodeId::new(0),
                span(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            )),
            hi: Box::new(HirExpr::new(
                HirNodeId::new(0),
                span(),
                HirType::I32,
                HirExprKind::IntLiteral(hi),
            )),
            signedness: RangeSignedness::default(),
        };
        let iterable = HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::RangeBinary(range),
        );
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable,
                body,
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            span(),
        )
    }

    /// `for (i of 0..n) { n = n + arr[i] }` — the accumulator *is* the upper
    /// bound. The scalar loop reads `n` once, before its first iteration; the
    /// rewrite would fold the partial sum into `n` and then size its residual
    /// from the folded value.
    fn reduction_over_its_bound() -> HirStmt {
        const ACC: u32 = 5;
        let value = arith(
            ArithOp::Add,
            local(ACC, HirType::I32),
            load(10, 0, HirType::I32),
            HirType::I32,
        );
        let assign = HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(ACC)),
                value: Box::new(value),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), span())],
            span(),
        );
        let range = HirRangeBinary {
            inclusive: false,
            lo: Box::new(HirExpr::new(
                HirNodeId::new(0),
                span(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            )),
            hi: Box::new(local(ACC, HirType::I32)),
            signedness: RangeSignedness::default(),
        };
        let iterable = HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::RangeBinary(range),
        );
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable,
                body,
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            span(),
        )
    }

    #[test]
    fn test_analyze_reduction_integer_add_returns_some() {
        let mut ids = NodeIdAllocator::new(0);
        let mut locals = vec![];
        let mut v = seeded(&mut ids, &mut locals);
        let stmt = reduction_loop(ArithOp::Add, HirType::I32);
        assert!(
            v.analyze_reduction(&stmt).is_ok(),
            "integer `acc = acc + arr[i]` must classify as a reduction"
        );
    }

    #[test]
    fn test_analyze_reduction_rejects_float_accumulator_under_default_contract() {
        let mut ids = NodeIdAllocator::new(0);
        let mut locals = vec![];
        let mut v = seeded(&mut ids, &mut locals);
        let stmt = reduction_loop(ArithOp::Add, HirType::F32);
        assert!(
            v.analyze_reduction(&stmt).is_err(),
            "float reassociation is illegal under FpMode::Contract → must stay scalar"
        );
    }

    #[test]
    fn test_analyze_reduction_rejects_float_accumulator_under_strict() {
        let mut ids = NodeIdAllocator::new(0);
        let mut locals = vec![];
        let mut v = seeded_with_fp_mode(&mut ids, &mut locals, FpMode::Strict);
        let stmt = reduction_loop(ArithOp::Add, HirType::F32);
        assert!(
            v.analyze_reduction(&stmt).is_err(),
            "FpMode::Strict forbids reassociation just like the Contract default"
        );
    }

    #[test]
    fn test_analyze_reduction_accepts_float_accumulator_under_fast() {
        let mut ids = NodeIdAllocator::new(0);
        let mut locals = vec![];
        let mut v = seeded_with_fp_mode(&mut ids, &mut locals, FpMode::Fast);
        let stmt = reduction_loop(ArithOp::Add, HirType::F32);
        assert!(
            v.analyze_reduction(&stmt).is_ok(),
            "FpMode::Fast is the explicit reassociation opt-in → float `acc = acc + arr[i]` \
             must classify as a reduction"
        );
    }

    #[test]
    fn test_analyze_reduction_accepts_integer_accumulator_regardless_of_fp_mode() {
        for fp_mode in [FpMode::Strict, FpMode::Contract, FpMode::Fast] {
            let mut ids = NodeIdAllocator::new(0);
            let mut locals = vec![];
            let mut v = seeded_with_fp_mode(&mut ids, &mut locals, fp_mode);
            let stmt = reduction_loop(ArithOp::Add, HirType::I32);
            assert!(
                v.analyze_reduction(&stmt).is_ok(),
                "two's-complement `+` reassociation is exact under every FpMode ({fp_mode:?})"
            );
        }
    }

    #[test]
    fn test_analyze_reduction_rejects_product_and_non_add() {
        for op in [ArithOp::Mul, ArithOp::Sub] {
            let mut ids = NodeIdAllocator::new(0);
            let mut locals = vec![];
            let mut v = seeded(&mut ids, &mut locals);
            let stmt = reduction_loop(op, HirType::I32);
            assert!(
                v.analyze_reduction(&stmt).is_err(),
                "`acc = acc {op:?} arr[i]` is out of scope (Add only)"
            );
        }
    }

    /// A reduction whose accumulator is one of the loop's bounds must stay
    /// scalar: the residual re-reads the bounds after the fold writes the
    /// accumulator, so it would size itself from the folded sum.
    #[test]
    fn test_analyze_reduction_refuses_an_accumulator_that_is_a_bound() {
        let mut ids = NodeIdAllocator::new(0);
        let mut locals = vec![];
        let mut v = seeded(&mut ids, &mut locals);
        match v.analyze_reduction(&reduction_over_its_bound()) {
            Ok(_) => panic!("a reduction over its own upper bound must stay scalar"),
            Err(refusal) => assert_eq!(
                refusal.blocker,
                Blocker::BoundNotLoopInvariant,
                "the refusal must name the bound the body writes; detail: {}",
                refusal.detail
            ),
        }
    }

    /// The same loop through the whole pass, at the level the vectorised-vs-
    /// scalar question is asked: the loop keeps its scalar form, so there is no
    /// second lowering for an optimisation level to disagree with.
    #[test]
    fn test_run_leaves_a_reduction_over_its_own_bound_scalar() {
        let mut program = axle_hir::program::HirProgram::new();
        program.push_function(axle_hir::program::HirFunction {
            id: axle_hir_core::ids::FunctionId::new(0),
            name: "main".into(),
            body: HirBlock::new(vec![reduction_over_its_bound()], span()),
            span: span(),
            ..Default::default()
        });
        let r = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        let changed = super::super::run(&mut program, SimdCapabilities::baseline());
        let log: Vec<axle_sema_decisions::Decision> = r
            .take()
            .into_iter()
            .filter(|d| d.pass == "auto_vectorize")
            .collect();
        assert_eq!(changed, Changed::No, "the loop must not be rewritten");
        assert!(
            matches!(
                &program.functions[0].body.stmts[0].kind,
                HirStmtKind::ForOf(_)
            ),
            "the loop must keep its scalar form"
        );
        assert!(
            log.iter()
                .any(|d| d.outcome == Outcome::Declined(Blocker::BoundNotLoopInvariant)),
            "the journal must name the bound the body writes: {log:?}"
        );
    }

    /// A span the vector width does not cover exactly keeps its seeded
    /// residual: `0..70` leaves 70 % lanes elements whatever lane count
    /// the host picks (70 is a multiple of none of 4, 8, 16).
    #[test]
    fn test_emit_reduction_shapes_vector_main_and_seeded_scalar_tail() {
        let mut ids = NodeIdAllocator::new(0);
        let mut locals = vec![];
        let mut v = seeded(&mut ids, &mut locals);
        let stmt = reduction_loop_to(ArithOp::Add, HirType::I32, 70);
        let plan = v.analyze_reduction(&stmt).expect("integer reduction");
        let out = v.emit_reduction(plan).expect("reduction emits");
        let HirStmtKind::Block(block) = &out.kind else {
            panic!("expected a Block, got {:?}", out.kind);
        };
        assert_eq!(block.stmts.len(), 4, "vacc init + main + fold + tail");
        assert!(matches!(block.stmts[0].kind, HirStmtKind::VariableDecl(_)));
        assert!(
            matches!(block.stmts[1].kind, HirStmtKind::ForLoop(_)),
            "second stmt is the vectorised main loop"
        );
        assert!(
            matches!(block.stmts[2].kind, HirStmtKind::Expression(_)),
            "third stmt folds vacc.sum() into acc"
        );
        assert!(
            matches!(block.stmts[3].kind, HirStmtKind::ForOf(_)),
            "fourth stmt is the seeded scalar tail"
        );
    }

    /// The mirror: `0..64` is an exact multiple of every lane count, so the
    /// residual provably runs zero times and is not emitted at all. It is
    /// built with `bounds_prechecks: Vec::new()`, so an unreachable one
    /// would carry a live guard and a live panic block for nothing.
    #[test]
    fn test_emit_reduction_omits_the_tail_when_the_span_is_exact() {
        let mut ids = NodeIdAllocator::new(0);
        let mut locals = vec![];
        let mut v = seeded(&mut ids, &mut locals);
        let stmt = reduction_loop(ArithOp::Add, HirType::I32);
        let plan = v.analyze_reduction(&stmt).expect("integer reduction");
        let out = v.emit_reduction(plan).expect("reduction emits");
        let HirStmtKind::Block(block) = &out.kind else {
            panic!("expected a Block, got {:?}", out.kind);
        };
        assert_eq!(block.stmts.len(), 3, "vacc init + main + fold, no tail");
        assert!(
            !block
                .stmts
                .iter()
                .any(|s| matches!(s.kind, HirStmtKind::ForOf(_))),
            "an exact span emits no residual `for-of`"
        );
    }

    #[test]
    fn test_emit_reduction_seeds_float_vacc_with_a_float_literal_under_fast() {
        let mut ids = NodeIdAllocator::new(0);
        let mut locals = vec![];
        let mut v = seeded_with_fp_mode(&mut ids, &mut locals, FpMode::Fast);
        let stmt = reduction_loop(ArithOp::Add, HirType::F32);
        let plan = v
            .analyze_reduction(&stmt)
            .expect("fast-mode float reduction");
        let out = v.emit_reduction(plan).expect("reduction emits");
        let HirStmtKind::Block(block) = &out.kind else {
            panic!("expected a Block, got {:?}", out.kind);
        };
        let HirStmtKind::VariableDecl(decl) = &block.stmts[0].kind else {
            panic!("expected the vacc init to be a VariableDecl");
        };
        let init = decl.init.as_ref().expect("vacc init has a value");
        let HirExprKind::Call(call) = &init.kind else {
            panic!(
                "expected the vacc init to be a Splat call, got {:?}",
                init.kind
            );
        };
        let zero = &call.args[0];
        assert!(
            matches!(zero.kind, HirExprKind::FloatLiteral(v) if v == 0.0),
            "a float lane shape must seed the identity as a FloatLiteral, not an \
             IntLiteral typed as float — codegen's IntLiteral lowering rejects a \
             float `.ty` outright, got {:?}",
            zero.kind
        );
    }

    #[test]
    fn test_expr_reads_local_detects_a_hidden_accumulator_read() {
        // `acc + arr[i]` as an addend would splat `acc` wrongly — caught.
        let e = arith(
            ArithOp::Add,
            local(5, HirType::I32),
            load(10, 0, HirType::I32),
            HirType::I32,
        );
        assert!(expr_reads_local(&e, LocalId::new(5)));
        assert!(!expr_reads_local(&e, LocalId::new(6)));
    }

    /// Run the pass over a one-function program and hand back its records.
    fn vectorisation_records(statements: Vec<HirStmt>) -> Vec<axle_sema_decisions::Decision> {
        let mut program = axle_hir::program::HirProgram::new();
        program.push_function(axle_hir::program::HirFunction {
            id: axle_hir_core::ids::FunctionId::new(0),
            name: "main".into(),
            body: HirBlock::new(statements, span()),
            span: span(),
            ..Default::default()
        });
        let r = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        let _ = super::super::run(&mut program, SimdCapabilities::baseline());
        r.take()
            .into_iter()
            .filter(|d| d.pass == "auto_vectorize")
            .collect()
    }

    /// Mark the loop's iterable so an assertion can name the site it expects.
    fn anchored(mut stmt: HirStmt, id: u32) -> HirStmt {
        if let HirStmtKind::ForOf(f) = &mut stmt.kind {
            f.iterable.id = HirNodeId::new(id);
        }
        stmt
    }

    /// A refusal a `for` loop earns points at that loop (function and node) and
    /// names a premise a loop can be given, not an unvarying trip-count verdict
    /// about a loop whose trip count was never the question.
    #[test]
    fn test_vectorisation_refusal_names_the_loop_and_a_loop_premise() {
        let log = vectorisation_records(vec![anchored(
            reduction_loop_to(ArithOp::Add, HirType::I32, 3),
            777,
        )]);
        assert_eq!(log.len(), 1, "one verdict per loop: {log:?}");
        assert_eq!(
            log[0].function,
            Some(axle_hir_core::ids::FunctionId::new(0))
        );
        assert_eq!(
            log[0].node,
            Some(HirNodeId::new(777)),
            "the record must name the loop it is about"
        );
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::TripCountBelowVectorFloor),
            "a loop recognised as a reduction and refused on its span says so"
        );
    }

    /// The store form's own refusal stands when the reduction form has nothing
    /// more specific to say: a loop matching neither shape is told the shape,
    /// once, in the form a `d[i] = …` loop would have reached.
    #[test]
    fn test_vectorisation_shape_refusal_names_the_store_form() {
        let mut stmt = anchored(reduction_loop_to(ArithOp::Add, HirType::I32, 64), 778);
        let HirStmtKind::ForOf(f) = &mut stmt.kind else {
            panic!("the fixture builds a `for … of`");
        };
        // A second statement in the body matches neither shape.
        let extra = f.body.stmts[0].clone();
        f.body.stmts.push(extra);

        let log = vectorisation_records(vec![stmt]);
        assert_eq!(log.len(), 1, "one verdict per loop: {log:?}");
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::LoopShapeNotVectorisable)
        );
        assert!(
            log[0].detail.contains("d[i]"),
            "the store form's refusal names the form it wanted: {}",
            log[0].detail
        );
    }
}
