//! Induction step and back-edge emission for the range loop.
//!
//! The `for-of` range engine carries its induction as a header φ, so closing
//! the iteration (increment, `!llvm.loop` metadata, branch back to the header)
//! is a unit of its own, separate from the body lowering before it.
//!
//! The step's wrap flags are a claim, not a decoration: `nsw`/`nuw` turn an
//! overflowing add into poison, which the header then branches on. They are
//! emitted only where the bound form proves the step stays inside the counter
//! type — see [`LatchOverflow`].

use axle_common::VectorizeHint;
use axle_hir_core::ty::ScalarSignedness;
use axle_hir_core::verdict::RangeSignedness;

use axle_hir::expr::HirRangeBinary;
use axle_hir::stmt::InclusiveStep;

use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Block, Value};
use axle_codegen_llvm_kernel::widths::{FlaggedOp, IntWrapFlags};

use super::compare::RangeCompare;
use crate::error::CodegenError;
use crate::expr::range_value::UpperBound;
use crate::labels;
use crate::loops::metadata;
use crate::ProgramCodegen;

/// Whether the step may carry `nsw`, given the counter type's signedness.
#[derive(Clone, Copy)]
pub(super) enum InductionNsw {
    /// The counter is a signed integer: every value it holds is the type's own,
    /// and the step stays at or below `hi`, so the signed addition fits.
    Allowed,
    /// The counter is an unsigned integer: its values above the signed ceiling
    /// are negative when read signed, so `i + 1` can overflow the signed
    /// interpretation.
    Forbidden,
}

impl InductionNsw {
    /// The verdict for the counter type's reading.
    pub(super) fn of(counter: ScalarSignedness) -> Self {
        if counter.is_signed() {
            Self::Allowed
        } else {
            Self::Forbidden
        }
    }
}

/// Whether the induction step may carry `nuw` (no-unsigned-wrap).
///
/// Sound only when sema proved both range bounds ≥ 0
/// ([`RangeSignedness::BothNonNeg`]): a range that can start negative (`for i
/// of -5..5`) steps through `-1 → 0`, an unsigned wrap that `nuw` would turn
/// into poison, which the header then branches on (immediate UB).
#[derive(Clone, Copy)]
pub(super) enum InductionNuw {
    /// Both bounds proven non-negative → `nuw` is sound.
    Allowed,
    /// Bounds may be negative → no `nuw`.
    Forbidden,
}

impl InductionNuw {
    /// The answer for a range's [`RangeSignedness`] stamp: a range that can
    /// start negative steps through `-1 → 0`, where a `nuw` add poisons the φ
    /// the header branches on.
    pub(super) fn of(stamp: RangeSignedness) -> Self {
        match stamp {
            RangeSignedness::BothNonNeg => Self::Allowed,
            RangeSignedness::MixedSigned => Self::Forbidden,
        }
    }
}

/// The wrap flags an exclusive range's latch step may carry.
///
/// Both claims rest on the same fact — an exclusive bound keeps `i < hi`, so
/// the step lands on `hi` at most — plus the signedness of the value space the
/// step runs in.
#[derive(Clone, Copy)]
pub(super) struct StepFlags {
    nsw: InductionNsw,
    nuw: InductionNuw,
}

impl StepFlags {
    /// The flags `lo..hi` permits: `i + 1 <= hi` is representable in the
    /// counter's own domain, so `nsw` holds for a signed counter and `nuw` for
    /// a pair of non-negative bounds.
    fn within(range: &HirRangeBinary, counter: ScalarSignedness) -> Self {
        Self {
            nsw: InductionNsw::of(counter),
            nuw: InductionNuw::of(range.signedness),
        }
    }

    /// The LLVM flags this pair stands for.
    fn llvm(self) -> IntWrapFlags {
        match (self.nsw, self.nuw) {
            (InductionNsw::Allowed, InductionNuw::Allowed) => IntWrapFlags::NSW_NUW,
            (InductionNsw::Allowed, InductionNuw::Forbidden) => IntWrapFlags::NSW,
            (InductionNsw::Forbidden, InductionNuw::Allowed) => IntWrapFlags::NUW,
            (InductionNsw::Forbidden, InductionNuw::Forbidden) => IntWrapFlags::WRAPPING,
        }
    }
}

/// Whether the latch's `i + 1` can leave the counter type's domain.
#[derive(Clone, Copy)]
pub(super) enum LatchOverflow {
    /// `lo..hi`: the header enters the body only with `i < hi`, so the step
    /// lands on `hi` at most — representable by construction, whatever `hi`
    /// is at run time. Also `lo..=hi` when sema stamped
    /// [`InclusiveStep::StaysInCounterType`]: `hi` is a literal below the
    /// type's last value, so `i <= hi` keeps `i + 1` representable.
    Fits { flags: StepFlags },
    /// `lo..=hi` with no such stamp: the last step runs from `hi` to `hi + 1`,
    /// and `hi` may be the type's last value. A wrap flag there would make that step poison,
    /// and the header's inclusive compare (`i <= hi`) is then a tautology once
    /// the value has wrapped — so the step carries no flags and one that wraps
    /// leaves the loop.
    ///
    /// `reading` is the order the header compares in, which is also the order a
    /// step past the last value wraps in: signed for a range that may start
    /// negative, unsigned for one proven non-negative.
    MayOverflow { reading: Signedness },
}

impl LatchOverflow {
    /// The verdict for a range's bound form under its stamped reading, and
    /// the loop's [`InclusiveStep`] stamp.
    pub(super) fn of(
        range: &HirRangeBinary,
        upper: UpperBound,
        counter: ScalarSignedness,
        inclusive_step: InclusiveStep,
    ) -> Self {
        match (upper, inclusive_step) {
            (UpperBound::Exclusive, InclusiveStep::MayLeaveCounterType)
            | (UpperBound::Exclusive, InclusiveStep::StaysInCounterType)
            | (UpperBound::Inclusive, InclusiveStep::StaysInCounterType) => Self::Fits {
                flags: StepFlags::within(range, counter),
            },
            (UpperBound::Inclusive, InclusiveStep::MayLeaveCounterType) => Self::MayOverflow {
                reading: RangeCompare::reading_of(range.signedness),
            },
        }
    }
}

/// One iteration's induction step: the φ value being stepped, the header the
/// back-edge returns to, the loop's exit, the loop-metadata hint it carries,
/// and whether the step may overflow the counter type.
#[derive(Clone, Copy)]
pub(super) struct InductionStep<'ctx> {
    pub(super) induction: Value<'ctx>,
    pub(super) header_bb: Block<'ctx>,
    pub(super) exit_bb: Block<'ctx>,
    pub(super) vectorize_hint: Option<VectorizeHint>,
    pub(super) overflow: LatchOverflow,
}

/// Emits `i = i + 1` with the flags the bound form proves, and the latch
/// branch — unconditional back to the header, or out of the loop when an
/// inclusive range's step wraps.
///
/// `nsw` rests on the counter's signedness and, for an exclusive range, on
/// `i + 1 <= hi`: the last step lands on `hi`, never past it, so the addition
/// is representable by the bound form itself. An inclusive range has that proof
/// only when sema stamped [`InclusiveStep::StaysInCounterType`]; without it the
/// last step leaves `hi`, so it takes the guarded shape.
fn emit_latch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    step: InductionStep<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let i_int = downcast::expect_int(step.induction, "range induction value is an integer")?;
    let one = cg.ir().const_exact(i_int.repr(), 1)?;
    let (next, latch_br) = match step.overflow {
        LatchOverflow::Fits { flags } => {
            let next = cg.ir().int_arith_flags(
                FlaggedOp::Add,
                i_int,
                one,
                flags.llvm(),
                labels::LL_LOOP_IND_INC,
            )?;
            (next, cg.ir().br(step.header_bb)?)
        }
        LatchOverflow::MayOverflow { reading } => {
            let next = cg.ir().int_arith_flags(
                FlaggedOp::Add,
                i_int,
                one,
                IntWrapFlags::WRAPPING,
                labels::LL_LOOP_IND_INC,
            )?;
            let wrapped = cg.ir().int_compare(
                IntCmp::ordered(OrderRel::Lt, reading),
                next,
                i_int,
                labels::LL_LOOP_IND_WRAP,
            )?;
            (
                next,
                cg.ir().cond_br(wrapped, step.exit_bb, step.header_bb)?,
            )
        }
    };
    if let Some(hint) = step.vectorize_hint {
        metadata::attach_loop_metadata(cg, latch_br, hint)?;
    }
    Ok(next.into())
}

/// Emits `next = i + 1` in a dedicated `update_bb` and branches back to
/// `header_bb`. Used only when the body can `continue` to this block; otherwise
/// [`emit_range_increment_in_body_tail`] folds the extra block into the body.
///
/// First closes the body's fall-through edge: body lowering emits no trailing
/// branch, so every body block that did not self-terminate (return / throw) is
/// wired to `update_bb` here.
///
/// Returns the SSA value of `next` (emitted by `emit_latch`), the second
/// incoming edge of the header φ after the preheader's `lo`. The step is
/// hardcoded to 1; other strides would need a new HIR shape.
pub(super) fn emit_range_update<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    update_bb: Block<'ctx>,
    step: InductionStep<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    cg.ir().branch_to(update_bb)?;
    cg.ir().position(update_bb);
    emit_latch(cg, step)
}

/// Increment-folded variant: emits `next = i + 1` at the **tail of the body
/// block** when the loop has no `continue` to service. It saves a block and an
/// unconditional branch per iteration against the `update_bb` path, which
/// matters at `-O0` where simplifycfg does not run.
///
/// Returns `(next_value, increment_bb)`. `increment_bb` is the block the builder
/// ended on after `lower_block`, which is not `body_bb` when the body opened
/// sub-blocks (an `if` whose merge becomes the tail); the caller wires the
/// header φ back-edge against it.
///
/// **Self-terminated body**: it has no fall-through to attach the increment to,
/// yet the header φ expects this predecessor. A fresh unreachable block carries
/// the increment and the back-edge; DCE drops it, and LLVM accepts an
/// unreachable φ predecessor.
pub(super) fn emit_range_increment_in_body_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    body_bb: Block<'ctx>,
    step: InductionStep<'ctx>,
) -> Result<(Value<'ctx>, Block<'ctx>), CodegenError> {
    // The current insert block is the one whose terminator becomes the back-edge.
    let increment_bb = cg.ir().insert_block().unwrap_or(body_bb);

    if cg.current_block_is_terminated() {
        let function = cg.current_function()?;
        let dead_bb = cg.ir().append_in(function, labels::LL_FOR_UPDATE_DEAD);
        cg.ir().position(dead_bb);
        let next = emit_latch(cg, step)?;
        return Ok((next, dead_bb));
    }

    let next = emit_latch(cg, step)?;
    Ok((next, increment_bb))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{LoopUnrollDirective, RangeSignedness};

    use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{
        HirBlock, HirForOfStmt, HirForPattern, HirStmt, HirStmtKind, InclusiveStep,
    };

    use axle_codegen_llvm_kernel::compare::Signedness;
    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::widths::IntWrapFlags;

    use super::{InductionNsw, InductionNuw, LatchOverflow, StepFlags};
    use crate::compile_hir_to_module;
    use crate::expr::range_value::UpperBound;

    fn sp() -> Span {
        Span::dummy()
    }

    fn int_lit(v: i128, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, HirExprKind::IntLiteral(v))
    }

    fn param(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    /// `fn f(n : T) { for i of lo..hi { } }` as IR text. The empty body keeps
    /// the latch the only shape under test.
    fn range_loop_ir(
        lo: HirExpr,
        hi: HirExpr,
        inclusive: bool,
        signedness: RangeSignedness,
    ) -> String {
        range_loop_with_ir(
            lo,
            hi,
            inclusive,
            signedness,
            Vec::new(),
            LoopUnrollDirective::Inherit,
        )
    }

    /// `fn f(n : T) { for i of lo..hi { body } }` as IR text, the loop carrying
    /// `directive` on its metadata.
    fn range_loop_with_ir(
        lo: HirExpr,
        hi: HirExpr,
        inclusive: bool,
        signedness: RangeSignedness,
        body: Vec<HirStmt>,
        directive: LoopUnrollDirective,
    ) -> String {
        range_loop_stamped_ir(
            lo,
            hi,
            inclusive,
            signedness,
            body,
            directive,
            InclusiveStep::default(),
        )
    }

    /// [`range_loop_with_ir`] with the loop carrying `inclusive_step`, the
    /// stamp sema's analysis would have written.
    fn range_loop_stamped_ir(
        lo: HirExpr,
        hi: HirExpr,
        inclusive: bool,
        signedness: RangeSignedness,
        body: Vec<HirStmt>,
        directive: LoopUnrollDirective,
        inclusive_step: InclusiveStep,
    ) -> String {
        let elem = lo.ty.clone();
        let iterable = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Range(Box::new(elem.clone())),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive,
                lo: Box::new(lo),
                hi: Box::new(hi),
                signedness,
            }),
        );
        let mut for_of = HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(0)),
            iterable,
            body: HirBlock::new(body, sp()),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        };
        for_of.meta.unroll_directive = directive;
        for_of.meta.inclusive_step = inclusive_step;
        let f = HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "n".into(),
                ty: elem,
                ..Default::default()
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::ForOf(for_of), sp())], sp()),
            span: sp(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("range loop must compile");
        module.verify().expect("valid IR");
        module.ir_text()
    }

    /// The range bound form the verdict tests read: `0..n` with the given
    /// inclusiveness and stamp.
    fn range_binary(inclusive: bool, signedness: RangeSignedness) -> HirRangeBinary {
        HirRangeBinary {
            inclusive,
            lo: Box::new(int_lit(0, HirType::I32)),
            hi: Box::new(param(HirType::I32)),
            signedness,
        }
    }

    /// The latch's induction step, so an assertion cannot pass over an
    /// unrelated instruction that happens to carry a flag.
    fn increment_line(ir: &str) -> &str {
        ir.lines()
            .find(|l| l.contains("loop.i.inc = add"))
            .unwrap_or_else(|| panic!("no induction step in:\n{ir}"))
    }

    /// An inclusive bound may be the counter type's last value at run time, so
    /// the latch carries neither wrap flag — either would make the final step
    /// poison — and the wrap compare closes the loop when the step leaves the
    /// type, instead of returning to a header compare that is then a tautology.
    #[test]
    fn test_inclusive_range_latch_carries_no_wrap_flags_and_guards_the_step() {
        let ir = range_loop_ir(
            int_lit(0, HirType::I32),
            param(HirType::I32),
            true,
            RangeSignedness::BothNonNeg,
        );
        let step = increment_line(&ir);
        assert!(
            step.contains(" = add i32 "),
            "an inclusive step must be a plain wrapping add: {step}"
        );
        assert!(
            !step.contains("nsw") && !step.contains("nuw"),
            "an inclusive step that may leave the counter type must claim no wrap flag: {step}"
        );
        assert!(
            ir.contains("loop.i.wrap = icmp ult"),
            "the non-negative reading detects the wrap unsigned:\n{ir}"
        );
        assert!(
            ir.contains("br i1 %loop.i.wrap, label %for.exit, label %for.header"),
            "a wrapped step must leave the loop, never re-enter it:\n{ir}"
        );
    }

    /// The signed reading of a range that may start negative detects the same
    /// departure with `slt`.
    #[test]
    fn test_inclusive_range_latch_guards_a_signed_reading_with_slt() {
        let ir = range_loop_ir(
            int_lit(-4, HirType::I32),
            param(HirType::I32),
            true,
            RangeSignedness::MixedSigned,
        );
        assert!(
            ir.contains("loop.i.wrap = icmp slt"),
            "a mixed-signed range compares the wrap signed:\n{ir}"
        );
        let step = increment_line(&ir);
        assert!(
            !step.contains("nsw") && !step.contains("nuw"),
            "a step that may leave the counter type must claim no wrap flag: {step}"
        );
    }

    /// `lo..hi` keeps `i < hi`, so the step lands on `hi` at most: both flags
    /// are proven and must survive.
    #[test]
    fn test_exclusive_range_latch_keeps_the_proven_wrap_flags() {
        let ir = range_loop_ir(
            int_lit(0, HirType::I32),
            param(HirType::I32),
            false,
            RangeSignedness::BothNonNeg,
        );
        assert!(
            increment_line(&ir).contains(" = add nuw nsw i32 "),
            "an exclusive non-negative range proves both flags:\n{ir}"
        );
        assert!(
            !ir.contains("loop.i.wrap"),
            "an exclusive range's step cannot leave the domain:\n{ir}"
        );
    }

    /// An unsigned counter's values above the signed ceiling are negative when
    /// read signed, so `nsw` is not a claim its step can make; `nuw` still is.
    #[test]
    fn test_unsigned_counter_latch_drops_nsw() {
        let ir = range_loop_ir(
            int_lit(0, HirType::U32),
            param(HirType::U32),
            false,
            RangeSignedness::BothNonNeg,
        );
        let step = increment_line(&ir);
        assert!(
            step.contains(" = add nuw i32 "),
            "an unsigned counter proves only `nuw`: {step}"
        );
        assert!(
            !step.contains("nsw"),
            "an unsigned counter's step is not a signed-addition claim: {step}"
        );
    }

    /// A signed counter may carry `nsw` whatever the range's stamp.
    #[test]
    fn test_induction_nsw_of_signed_counter_allows_nsw() {
        assert!(matches!(
            InductionNsw::of(ScalarSignedness::Signed),
            InductionNsw::Allowed
        ));
    }

    /// An unsigned counter's values above the signed ceiling read as negative, so
    /// `nsw` is not a claim its step can make.
    #[test]
    fn test_induction_nsw_of_unsigned_counter_forbids_nsw() {
        assert!(matches!(
            InductionNsw::of(ScalarSignedness::Unsigned),
            InductionNsw::Forbidden
        ));
    }

    /// Both bounds proven non-negative: the step never crosses `-1 → 0`.
    #[test]
    fn test_induction_nuw_of_non_negative_range_allows_nuw() {
        assert!(matches!(
            InductionNuw::of(RangeSignedness::BothNonNeg),
            InductionNuw::Allowed
        ));
    }

    /// A range that may start negative steps through `-1 → 0`, an unsigned wrap.
    #[test]
    fn test_induction_nuw_of_mixed_sign_range_forbids_nuw() {
        assert!(matches!(
            InductionNuw::of(RangeSignedness::MixedSigned),
            InductionNuw::Forbidden
        ));
    }

    /// Each pair of claims stands for exactly one flag set; a swapped arm would
    /// put `nuw` where the proof only gives `nsw`.
    #[test]
    fn test_step_flags_llvm_maps_each_claim_pair_to_its_flag_set() {
        assert_eq!(
            StepFlags {
                nsw: InductionNsw::Allowed,
                nuw: InductionNuw::Allowed,
            }
            .llvm(),
            IntWrapFlags::NSW_NUW
        );
        assert_eq!(
            StepFlags {
                nsw: InductionNsw::Allowed,
                nuw: InductionNuw::Forbidden,
            }
            .llvm(),
            IntWrapFlags::NSW
        );
        assert_eq!(
            StepFlags {
                nsw: InductionNsw::Forbidden,
                nuw: InductionNuw::Allowed,
            }
            .llvm(),
            IntWrapFlags::NUW
        );
        assert_eq!(
            StepFlags {
                nsw: InductionNsw::Forbidden,
                nuw: InductionNuw::Forbidden,
            }
            .llvm(),
            IntWrapFlags::WRAPPING
        );
    }

    /// `lo..hi` keeps `i < hi`, so an exclusive bound proves the step fits: the
    /// verdict is `Fits` and carries the range's flags.
    #[test]
    fn test_latch_overflow_exclusive_bound_fits_with_the_range_flags() {
        let range = range_binary(false, RangeSignedness::BothNonNeg);
        match LatchOverflow::of(
            &range,
            UpperBound::Exclusive,
            ScalarSignedness::Signed,
            InclusiveStep::default(),
        ) {
            LatchOverflow::Fits { flags } => assert_eq!(flags.llvm(), IntWrapFlags::NSW_NUW),
            LatchOverflow::MayOverflow { .. } => {
                panic!("an exclusive bound must not guard its step")
            }
        }
    }

    /// A mixed-sign exclusive range keeps the signed claim and loses the unsigned
    /// one, the verdict the IR test below observes.
    #[test]
    fn test_latch_overflow_exclusive_mixed_sign_range_keeps_only_nsw() {
        let range = range_binary(false, RangeSignedness::MixedSigned);
        match LatchOverflow::of(
            &range,
            UpperBound::Exclusive,
            ScalarSignedness::Signed,
            InclusiveStep::default(),
        ) {
            LatchOverflow::Fits { flags } => assert_eq!(flags.llvm(), IntWrapFlags::NSW),
            LatchOverflow::MayOverflow { .. } => {
                panic!("an exclusive bound must not guard its step")
            }
        }
    }

    /// An inclusive bound's wrap test reads in the range's own order: unsigned
    /// for a non-negative range, signed for a mixed-sign one.
    #[test]
    fn test_latch_overflow_inclusive_bound_reads_in_the_range_order() {
        let non_negative = range_binary(true, RangeSignedness::BothNonNeg);
        let mixed = range_binary(true, RangeSignedness::MixedSigned);
        match LatchOverflow::of(
            &non_negative,
            UpperBound::Inclusive,
            ScalarSignedness::Signed,
            InclusiveStep::default(),
        ) {
            LatchOverflow::MayOverflow { reading } => assert_eq!(reading, Signedness::Unsigned),
            LatchOverflow::Fits { .. } => panic!("an inclusive bound may overflow its step"),
        }
        match LatchOverflow::of(
            &mixed,
            UpperBound::Inclusive,
            ScalarSignedness::Signed,
            InclusiveStep::default(),
        ) {
            LatchOverflow::MayOverflow { reading } => assert_eq!(reading, Signedness::Signed),
            LatchOverflow::Fits { .. } => panic!("an inclusive bound may overflow its step"),
        }
    }

    /// An inclusive bound sema proved below the type's last value fits like an
    /// exclusive one and carries the same flags.
    #[test]
    fn test_latch_overflow_inclusive_bound_stamped_in_type_fits_with_the_range_flags() {
        let range = range_binary(true, RangeSignedness::BothNonNeg);
        match LatchOverflow::of(
            &range,
            UpperBound::Inclusive,
            ScalarSignedness::Signed,
            InclusiveStep::StaysInCounterType,
        ) {
            LatchOverflow::Fits { flags } => assert_eq!(flags.llvm(), IntWrapFlags::NSW_NUW),
            LatchOverflow::MayOverflow { .. } => {
                panic!("a bound stamped in-type must not guard its step")
            }
        }
    }

    /// A literal bound below the type's last value makes the inclusive latch
    /// the exclusive one: flagged add, unconditional back-edge, no wrap compare.
    #[test]
    fn test_inclusive_range_latch_with_a_stamped_literal_bound_is_unconditional() {
        let ir = range_loop_stamped_ir(
            int_lit(0, HirType::I32),
            int_lit(100, HirType::I32),
            true,
            RangeSignedness::BothNonNeg,
            Vec::new(),
            LoopUnrollDirective::Inherit,
            InclusiveStep::StaysInCounterType,
        );
        assert!(
            increment_line(&ir).contains(" = add nuw nsw i32 "),
            "an in-type inclusive step proves both flags:\n{ir}"
        );
        assert!(
            !ir.contains("loop.i.wrap"),
            "an in-type inclusive step needs no wrap compare:\n{ir}"
        );
    }

    /// Without the stamp — a bound that is the type's last value, or one only
    /// known at run time — the guarded latch stays.
    #[test]
    fn test_inclusive_range_latch_without_the_stamp_keeps_the_wrap_guard() {
        for hi in [
            int_lit(i128::from(i32::MAX), HirType::I32),
            param(HirType::I32),
        ] {
            let ir = range_loop_stamped_ir(
                int_lit(0, HirType::I32),
                hi,
                true,
                RangeSignedness::BothNonNeg,
                Vec::new(),
                LoopUnrollDirective::Inherit,
                InclusiveStep::MayLeaveCounterType,
            );
            assert!(ir.contains("loop.i.wrap = icmp ult"), "{ir}");
            assert!(!increment_line(&ir).contains("nsw"), "{ir}");
        }
    }

    /// A signed counter over a range that may start negative keeps `nsw` but
    /// drops `nuw`, since the step can cross `-1 → 0`.
    #[test]
    fn test_exclusive_mixed_sign_latch_keeps_nsw_and_drops_nuw() {
        let ir = range_loop_ir(
            int_lit(-4, HirType::I32),
            param(HirType::I32),
            false,
            RangeSignedness::MixedSigned,
        );
        let step = increment_line(&ir);
        assert!(step.contains(" = add nsw i32 "), "{step}");
        assert!(!step.contains("nuw"), "{step}");
    }

    /// An unsigned counter over a mixed-sign range proves neither flag, so the
    /// step is a plain wrapping add.
    #[test]
    fn test_unsigned_counter_mixed_sign_latch_carries_no_wrap_flag() {
        let ir = range_loop_ir(
            int_lit(0, HirType::U32),
            param(HirType::U32),
            false,
            RangeSignedness::MixedSigned,
        );
        let step = increment_line(&ir);
        assert!(step.contains(" = add i32 "), "{step}");
        assert!(!step.contains("nsw") && !step.contains("nuw"), "{step}");
    }

    /// The wrap test follows the range's reading, not the counter's type: a
    /// mixed-sign inclusive range detects the departure with `slt`, even on a
    /// `u32` counter, so it agrees with the header's own compare.
    #[test]
    fn test_inclusive_unsigned_counter_mixed_sign_detects_the_wrap_signed() {
        let ir = range_loop_ir(
            int_lit(0, HirType::U32),
            param(HirType::U32),
            true,
            RangeSignedness::MixedSigned,
        );
        assert!(ir.contains("loop.i.wrap = icmp slt i32"), "{ir}");
    }

    /// The induction steps by exactly one; another stride would need a new HIR
    /// shape.
    #[test]
    fn test_range_induction_step_adds_the_constant_one() {
        let ir = range_loop_ir(
            int_lit(0, HirType::I32),
            param(HirType::I32),
            false,
            RangeSignedness::BothNonNeg,
        );
        assert!(increment_line(&ir).trim_end().ends_with(", 1"), "{ir}");
    }

    /// A body that always returns leaves no fall-through to attach the step to,
    /// so the step and its back-edge sit in the dead block.
    #[test]
    fn test_range_body_that_always_returns_places_the_step_in_a_dead_block() {
        let ir = range_loop_with_ir(
            int_lit(0, HirType::I32),
            param(HirType::I32),
            false,
            RangeSignedness::BothNonNeg,
            vec![HirStmt::new(HirStmtKind::Return(None), sp())],
            LoopUnrollDirective::Inherit,
        );
        let dead = ir.split("for.update.dead:").nth(1).unwrap_or("");
        assert!(dead.contains("loop.i.inc = add"), "{ir}");
        assert!(dead.contains("br label %for.header"), "{ir}");
    }

    /// An `@unroll` directive on a range loop reaches its back-edge as the unroll
    /// count LLVM reads.
    #[test]
    fn test_range_loop_boost_directive_attaches_the_unroll_count_to_the_latch() {
        let factor = NonZeroU32::new(4).expect("literal is non-zero");
        let ir = range_loop_with_ir(
            int_lit(0, HirType::I32),
            param(HirType::I32),
            false,
            RangeSignedness::BothNonNeg,
            Vec::new(),
            LoopUnrollDirective::Boost(factor),
        );
        assert!(ir.contains("\"llvm.loop.unroll.count\", i32 4"), "{ir}");
    }

    /// Without a directive the range loop's back-edge carries no loop metadata.
    #[test]
    fn test_range_loop_inherited_directive_attaches_no_loop_metadata() {
        let ir = range_loop_with_ir(
            int_lit(0, HirType::I32),
            param(HirType::I32),
            false,
            RangeSignedness::BothNonNeg,
            Vec::new(),
            LoopUnrollDirective::Inherit,
        );
        assert!(!ir.contains("!llvm.loop !"), "{ir}");
    }
}
