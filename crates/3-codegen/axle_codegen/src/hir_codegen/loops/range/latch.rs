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
use axle_hir::{HirRangeBinary, RangeSignedness, ScalarSignedness};

use axle_codegen_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Block, Value};
use axle_codegen_kernel::widths::{FlaggedOp, IntWrapFlags};

use super::compare::RangeCompare;
use crate::error::CodegenError;
use crate::hir_codegen::expr::range_value::UpperBound;
use crate::hir_codegen::loops::metadata;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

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

impl InductionNuw {
    /// The answer for a range's `RangeSignedness` stamp: a range that can start
    /// negative steps through `-1 → 0`, where a `nuw` add poisons the φ the
    /// header branches on.
    pub(super) fn of(stamp: RangeSignedness) -> Self {
        match stamp {
            RangeSignedness::BothNonNeg => Self::Allowed,
            RangeSignedness::MixedSigned => Self::Forbidden,
        }
    }
}

/// Whether the induction step may carry `nuw` (no-unsigned-wrap). Sound only
/// when sema proved both range bounds ≥ 0 (`RangeSignedness::BothNonNeg`): a
/// range that can start negative (`for i of -5..5`) steps through `-1 → 0`, an
/// unsigned wrap that `nuw` would turn into poison, which the header then
/// branches on (immediate UB).
#[derive(Clone, Copy)]
pub(super) enum InductionNuw {
    /// Both bounds proven non-negative → `nuw` is sound.
    Allowed,
    /// Bounds may be negative → no `nuw`.
    Forbidden,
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
    /// is at run time.
    Fits { flags: StepFlags },
    /// `lo..=hi`: the last step runs from `hi` to `hi + 1`, and `hi` may be
    /// the type's last value. A wrap flag there would make that step poison,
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
    /// The verdict for a range's bound form under its stamped reading.
    pub(super) fn of(range: &HirRangeBinary, upper: UpperBound, counter: ScalarSignedness) -> Self {
        match upper {
            UpperBound::Exclusive => Self::Fits {
                flags: StepFlags::within(range, counter),
            },
            UpperBound::Inclusive => Self::MayOverflow {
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
/// is representable by the bound form itself. An inclusive range has no such
/// proof — its last step leaves `hi` — so it takes the guarded shape.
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
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirForOfStmt, HirForPattern, HirFunction, HirNodeId,
        HirParameter, HirProgram, HirRangeBinary, HirStmt, HirStmtKind, HirType, LocalId, ParamId,
        RangeSignedness,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::compile_hir_to_module;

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
        let f = HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "n".into(),
                ty: elem,
                ..Default::default()
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::ForOf(HirForOfStmt {
                        pattern: HirForPattern::Identifier(LocalId::new(0)),
                        iterable,
                        body: HirBlock::new(vec![], sp()),
                        bounds_prechecks: Vec::new(),
                        has_outer_continue: false,
                        meta: Default::default(),
                    }),
                    sp(),
                )],
                sp(),
            ),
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
}
