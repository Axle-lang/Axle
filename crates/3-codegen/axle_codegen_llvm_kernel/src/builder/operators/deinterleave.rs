//! One member out of a bundle of interleaved records.
//!
//! A buffer of `stride`-element records read in one wide load is a bundle whose
//! lane `stride * j + member` is the `member`-th element of record `j`. The
//! members of every record, gathered into a bundle of their own, are one
//! `shufflevector` whose mask counts by the stride — the form the target
//! selects a de-interleaving sequence for, and the one the loop vectoriser
//! recognises as an interleaved access.

use axle_common::IntBits;
use inkwell::types::VectorType;

use crate::builder::sealed::Wraps;
use crate::builder::{FnBuilder, IrError, IrResult, Vector};

const STRIDE_BELOW_TWO: &str = "deinterleave: a record of fewer than two elements has no members";
const MEMBER_PAST_THE_RECORD: &str = "deinterleave: the member is not one of the record's";
const PARTIAL_RECORD: &str = "deinterleave: the bundle is not a whole number of records";
const NO_RECORDS: &str = "deinterleave: the bundle holds no record";

impl<'ctx> FnBuilder<'ctx, '_> {
    /// The bundle of element `member` of each `stride`-element record of
    /// `records`, in record order.
    ///
    /// Refuses a stride below two, a member the record does not hold, a bundle
    /// of no lanes and a bundle that is not a whole number of records, as values: each is a caller
    /// that read the wrong width, and a shuffle built for it would pick lanes of
    /// the neighbouring record.
    pub fn deinterleave(
        &self,
        records: Vector<'ctx>,
        stride: u32,
        member: u32,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        if stride < 2 {
            return Err(IrError::shape(STRIDE_BELOW_TWO));
        }

        if member >= stride {
            return Err(IrError::shape(MEMBER_PAST_THE_RECORD));
        }

        let lanes = records.repr().lanes();
        if lanes == 0 {
            return Err(IrError::shape(NO_RECORDS));
        }

        if !lanes.is_multiple_of(stride) {
            return Err(IrError::shape(PARTIAL_RECORD));
        }

        // `record * stride + member < lanes`, so the index cannot overflow.
        let picks = (0..lanes / stride)
            .map(|record| {
                let lane = record * stride + member;
                self.const_int(IntBits::B32, i128::from(lane))
                    .map(|index| index.llvm())
            })
            .collect::<IrResult<Vec<_>>>()?;

        let mask = Vector::wrap(VectorType::const_vector(&picks));
        self.shuffle_vector(records, records, mask, name)
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use crate::builder::{with_fn_builder, IrError};

    const RECORDS: u32 = 4;
    const STRIDE: u32 = 3;

    #[test]
    fn test_deinterleave_keeps_one_member_of_each_record() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().int(IntBits::B32), RECORDS * STRIDE)
                .expect("i32x12 is a vector");
            let wide = fb.load(bundle, base, "wide").expect("load emits");
            let kept = fb
                .deinterleave(wide, STRIDE, 1, "member")
                .expect("a whole number of records");
            assert_eq!(kept.repr().lanes(), RECORDS);
            let ir = module.ir_text();
            assert!(
                ir.contains("<4 x i32> <i32 1, i32 4, i32 7, i32 10>"),
                "{ir}"
            );
        });
    }

    #[test]
    fn test_deinterleave_refuses_a_member_outside_the_record() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().int(IntBits::B32), RECORDS * STRIDE)
                .expect("i32x12 is a vector");
            let wide = fb.load(bundle, base, "wide").expect("load emits");
            let refused = fb.deinterleave(wide, STRIDE, STRIDE, "member");
            assert!(matches!(refused, Err(IrError::Shape { .. })), "{refused:?}");
            assert!(!module.ir_text().contains("shufflevector"));
        });
    }

    #[test]
    fn test_deinterleave_refuses_a_partial_record_and_a_stride_below_two() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().int(IntBits::B32), RECORDS * STRIDE + 1)
                .expect("i32x13 is a vector");
            let wide = fb.load(bundle, base, "wide").expect("load emits");
            let partial = fb.deinterleave(wide, STRIDE, 0, "member");
            assert!(matches!(partial, Err(IrError::Shape { .. })), "{partial:?}");
            let single = fb.deinterleave(wide, 1, 0, "member");
            assert!(matches!(single, Err(IrError::Shape { .. })), "{single:?}");
        });
    }
}
