//! Why a loop stays scalar: one variant per reason.
//!
//! Entry: raised by the legality checks and by the plan.
//! Exit: a value in the verdict. A refusal changes nothing — the caller still
//! holds its loop — and carries no text: the consumer words each variant in its
//! own journal, and an exhaustive match there breaks the build when a reason is
//! added.

use crate::vectorize::description::Unsupported;

/// The reason a loop is not vectorised.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The description names a node, temporary or accumulator that does not exist
    /// or is not defined before it is read.
    MalformedDescription,
    /// The caller could not express a part of the loop.
    Unsupported(Unsupported),
    /// The body neither stores nor reduces, so there is nothing to vectorise.
    NoEffect,
    /// A loop bound could carry an effect, so it cannot be read once per shape.
    BoundNotDuplicable,
    /// The body writes a local a bound reads.
    BoundWrittenByLoop,
    /// The induction is read as data, and a lane's value of it differs.
    InductionUsedAsValue,
    /// An accumulator is read inside an expression, but its value changes each
    /// iteration.
    AccumulatorRead,
    /// An index does not change with the induction.
    IndexDoesNotMove,
    /// An index advances by a distance no record spans — backwards, or further
    /// than the widest record.
    NonUnitStride,
    /// An index is a runtime distance from the induction, not a literal one.
    OffsetNotConstant,
    /// A store is not at the induction's own index.
    StoreNotAtInduction,
    /// A lane the scalar loop would skip could trap (an integer division).
    MayTrap,
    /// A bitwise operator over float lanes.
    BitwiseOnFloat,
    /// A shift whose count differs from one lane to the next.
    ShiftCountVaries,
    /// A remainder over float lanes.
    RemainderOnFloat,
    /// A conversion the baseline target has no packed instruction for.
    ConversionWithoutPackedForm,
    /// The two operands of an operation are in different lanes.
    MixedLanes,
    /// A select's condition, or an operand of a mask operation, holds no mask.
    MaskExpected,
    /// A mask is read as a number: as an arm, an operand, a stored value or a
    /// reduced one.
    MaskUsedAsValue,
    /// A mask is not as wide as the lanes it selects between, or as the masks
    /// it joins or negates.
    MaskWidthMismatch,
    /// A load evaluated for lanes the scalar loop skips — under a select arm or
    /// the right clause of a joined mask — names a place nothing else in the
    /// iteration reaches, so it could touch memory the scalar loop never would.
    SpeculatedLoadUnreached,
    /// A body is too large to walk within the engine's bound.
    TooLarge,
    /// A temporary is read before its `let`, or defined twice.
    TemporaryNotDefined,
    /// Two reductions fold into one accumulator.
    AccumulatorReducedTwice,
    /// A bitwise reduction over float lanes.
    BitwiseReductionOnFloat,
    /// A float reduction would be reassociated and the function has not allowed that.
    FloatReassociation,
    /// A lane reads what an earlier iteration writes, or a later one overwrites.
    LoopCarriedDependence,
    /// A lane has no vector form.
    LaneNotVectorisable,
    /// No register width the target executes is filled by the trip count.
    TripCountBelowVectorFloor,
    /// A guard is owed but the loop does not start at a literal that keeps every
    /// guarded index non-negative.
    StartNotNonNegativeLiteral,
    /// An interleaved access names an element outside the record its stride
    /// spans: the offset is negative or not below the stride.
    InterleaveOffsetOutsideStride,
    /// The members of an interleaved buffer the body reads do not cover every
    /// element of the record, so the wide read would touch elements the scalar
    /// loop never does.
    InterleaveGroupHasGap,
    /// A buffer read at a stride may be the one a statement of the body writes,
    /// and a wide read before the stores would miss what an earlier iteration
    /// stored.
    InterleavedBufferMayBeWritten,
}
