//! How one buffer access moves with the induction.
//!
//! Entry: the caller's index, stated as a [`Recurrence`] over the induction.
//! Exit: an [`AccessShape`] — one element per iteration a literal away from the
//! induction, or one member of a record that spans a few elements — or the
//! refusal naming why the index is neither. The classification is the
//! algebra's answer about the recurrence, never a reading of how the index was
//! spelled.

use crate::induction::Recurrence;

use super::description::{BufferId, GuardOwed, IndexKey, INDUCTION_LEVEL};
use crate::vectorize::refusal::Refusal;

/// The most elements one record of an interleaved buffer spans. Four covers the
/// pixel and complex-pair layouts programs write; a wider record would read
/// more memory per lane than a register's worth of members repays.
pub const MAX_INTERLEAVE_STRIDE: u32 = 4;

/// One buffer access at an index that moves with the induction.
#[derive(Clone, Debug)]
pub struct Access {
    /// The buffer addressed.
    pub buffer: BufferId,
    /// The index, as a recurrence over [`INDUCTION_LEVEL`] with the induction's
    /// first value as origin: `i` is `counter(0, level, 1)`, `i + 3` adds 3,
    /// `3 * i + 1` steps by 3 from 1.
    pub index: Recurrence<IndexKey>,
    /// What the scalar access owed.
    pub guard: GuardOwed,
}

/// Where an access sits relative to the induction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessShape {
    /// One element per iteration, `offset` elements from the induction:
    /// `s[i + offset]`.
    Unit {
        /// Elements from the induction; negative reads behind it.
        offset: i64,
    },
    /// One member of a record `stride` elements wide, the record advancing one
    /// per iteration: `s[stride * i + member]`.
    Member {
        /// Elements in one record, at least two.
        stride: u32,
        /// Which element of the record, below `stride`.
        member: u32,
    },
}

impl AccessShape {
    /// Elements one iteration advances the access.
    pub fn stride(self) -> u32 {
        match self {
            AccessShape::Unit { .. } => 1,
            AccessShape::Member { stride, .. } => stride,
        }
    }

    /// The offset from the induction of a plain element, or the member a
    /// record access reads.
    pub fn offset(self) -> i64 {
        match self {
            AccessShape::Unit { offset } => offset,
            AccessShape::Member { member, .. } => i64::from(member),
        }
    }
}

impl Access {
    /// What the index is, when it is one the engine knows how to lane.
    pub fn shape(&self) -> Result<AccessShape, Refusal> {
        let stride = self.stride()?;
        let origin = self.constant_origin()?;
        match stride {
            1 => Ok(AccessShape::Unit { offset: origin }),
            _ => {
                let member = u32::try_from(origin)
                    .ok()
                    .filter(|member| *member < stride)
                    .ok_or(Refusal::InterleaveOffsetOutsideStride)?;
                Ok(AccessShape::Member { stride, member })
            }
        }
    }

    /// The constant offset from the induction, when the index is one lane per
    /// iteration and a literal away from it.
    pub fn offset(&self) -> Result<i64, Refusal> {
        match self.stride()? {
            1 => self.constant_origin(),
            _ => Err(Refusal::NonUnitStride),
        }
    }

    /// Elements the index advances per iteration, within what a record may span.
    fn stride(&self) -> Result<u32, Refusal> {
        let mut strides = self.index.strides();
        let Some((level, stride)) = strides.next() else {
            return Err(Refusal::IndexDoesNotMove);
        };

        if strides.next().is_some() || level != INDUCTION_LEVEL {
            return Err(Refusal::MalformedDescription);
        }
        u32::try_from(stride)
            .ok()
            .filter(|stride| (1..=MAX_INTERLEAVE_STRIDE).contains(stride))
            .ok_or(Refusal::NonUnitStride)
    }

    /// The index on the iteration the induction starts at, when it is a literal.
    fn constant_origin(&self) -> Result<i64, Refusal> {
        let origin = self.index.invariant_part();
        if !origin.is_constant() {
            return Err(Refusal::OffsetNotConstant);
        }
        i64::try_from(origin.constant_term()).map_err(|_| Refusal::OffsetNotConstant)
    }
}

#[cfg(test)]
mod tests {
    use crate::induction::Poly;

    use super::*;

    fn index(offset: i128, stride: i128) -> Recurrence<IndexKey> {
        let origin = Poly::constant(offset).expect("a small literal");
        Recurrence::counter(origin, INDUCTION_LEVEL, stride)
    }

    fn access(index: Recurrence<IndexKey>) -> Access {
        Access {
            buffer: BufferId(0),
            index,
            guard: GuardOwed::Nothing,
        }
    }

    #[test]
    fn test_access_offset_reads_the_literal_away_from_the_induction() {
        assert_eq!(access(index(0, 1)).offset(), Ok(0));
        assert_eq!(access(index(-3, 1)).offset(), Ok(-3));
        assert_eq!(access(index(5, 1)).offset(), Ok(5));
    }

    #[test]
    fn test_access_offset_refuses_a_stride_other_than_one() {
        assert_eq!(access(index(0, 2)).offset(), Err(Refusal::NonUnitStride));
        assert_eq!(access(index(0, -1)).offset(), Err(Refusal::NonUnitStride));
    }

    #[test]
    fn test_access_offset_refuses_an_index_that_does_not_move() {
        let fixed = Recurrence::invariant(Poly::constant(4).expect("literal"));
        assert_eq!(access(fixed).offset(), Err(Refusal::IndexDoesNotMove));
    }

    #[test]
    fn test_access_offset_refuses_a_runtime_offset() {
        let origin = Poly::key(IndexKey(7));
        let shifted = Recurrence::counter(origin, INDUCTION_LEVEL, 1);
        assert_eq!(access(shifted).offset(), Err(Refusal::OffsetNotConstant));
    }

    #[test]
    fn test_access_shape_of_a_unit_stride_is_the_offset() {
        assert_eq!(
            access(index(-2, 1)).shape(),
            Ok(AccessShape::Unit { offset: -2 })
        );
    }

    #[test]
    fn test_access_shape_names_the_member_of_a_record() {
        for member in 0..3 {
            assert_eq!(
                access(index(i128::from(member), 3)).shape(),
                Ok(AccessShape::Member { stride: 3, member })
            );
        }
    }

    #[test]
    fn test_access_shape_refuses_an_offset_outside_the_record() {
        for offset in [-1, 3, 4] {
            assert_eq!(
                access(index(offset, 3)).shape(),
                Err(Refusal::InterleaveOffsetOutsideStride),
                "offset {offset}"
            );
        }
    }

    #[test]
    fn test_access_shape_refuses_a_record_wider_than_the_limit_and_a_backward_walk() {
        let wide = i128::from(MAX_INTERLEAVE_STRIDE) + 1;
        assert_eq!(access(index(0, wide)).shape(), Err(Refusal::NonUnitStride));
        assert_eq!(access(index(0, -3)).shape(), Err(Refusal::NonUnitStride));
    }

    #[test]
    fn test_access_shape_refuses_a_runtime_member() {
        let origin = Poly::key(IndexKey(1));
        let shifted = Recurrence::counter(origin, INDUCTION_LEVEL, 3);
        assert_eq!(access(shifted).shape(), Err(Refusal::OffsetNotConstant));
    }
}
