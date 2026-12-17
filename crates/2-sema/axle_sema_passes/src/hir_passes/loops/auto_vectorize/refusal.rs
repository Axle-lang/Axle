//! The auto-vectoriser's refusals in the decision journal's words: each reason
//! once.
//!
//! Entry: a [`Reason`] the engine returned, or a loop the entry door could not
//! even describe. Exit: a [`Refusal`] — the premise a reader can supply
//! ([`Blocker`]) and the term that was missing at *this* loop (`detail`). The one
//! match over the engine's reasons is exhaustive, so a reason added to the
//! engine breaks this file until it is worded.

use axle_sema_decisions::Blocker;
use axle_sema_kernel::vectorize::{Refusal as Reason, Unsupported};

/// Why one attempt on a loop left it scalar, with the term that said so.
///
/// The blocker is the premise a reader can supply; the detail is what at *this*
/// loop was missing it. The two travel together because the journal prints them
/// on one line and the record site never saw the loop's shape.
#[derive(Debug, Clone, Copy)]
pub(super) struct Refusal {
    pub(super) blocker: Blocker,
    pub(super) detail: &'static str,
    pub(super) standing: Standing,
}

/// Whether the refused statement was a loop this rewrite could have taken, so
/// the journal owes it a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standing {
    /// A loop of a form the pass reads, left scalar for the reason given.
    Candidate,
    /// A `while` that counts nothing: no vector loop was ever on offer.
    NotACandidate,
}

/// The statement is not the `for … of` form this pass recognises.
pub(super) const NOT_A_FOR_OF_RANGE: &str = "the loop is not a `for … of` over a range";
/// The pattern binds a tuple, so the loop names no single induction to index by.
pub(super) const PATTERN_DESTRUCTURES_ITERATION: &str =
    "the pattern destructures the iteration value";
/// The iterable is not a range the pass can count lanes over.
pub(super) const NOT_A_RANGE: &str = "the loop iterates something other than a range";
/// The iterable's type is not a range carrying its counter element type.
pub(super) const NO_COUNTER_TYPE_ON_RANGE: &str = "the range carries no counter type";
/// The statement is not a `while` that steps a counter by one toward a bound,
/// with the counter declared just before it.
pub(super) const NOT_A_COUNTED_WHILE: &str = "the loop is not a counted `while`";
/// The body writes the counter besides its one step.
pub(super) const COUNTER_WRITTEN_IN_BODY: &str =
    "the body writes the loop counter besides its one step";
/// The body leaves or skips an iteration, so the step does not run every time.
pub(super) const EXITS_BEFORE_THE_STEP: &str =
    "the body breaks or continues, so the step does not run on every iteration";
/// The body writes a local or parameter a bound reads, which a `while` tests again each time.
pub(super) const BOUND_WRITTEN_IN_BODY: &str =
    "the body writes a name a bound reads, which the `while` tests again each iteration";
/// The author wrote `@vectorize(disable)` on the loop.
pub(super) const VECTORIZATION_DISABLED_BY_HINT: &str =
    "the loop carries `@vectorize(disable)`, which keeps it scalar";
/// The function has no fresh `LocalId` left for the rewrite's own locals.
pub(super) const LOCAL_ID_SPACE_EXHAUSTED: &str = "the function has no local id left to mint";

impl Refusal {
    /// A refusal that says only "not the form this rewrite recognises".
    pub(super) fn shape(detail: &'static str) -> Self {
        Self {
            blocker: Blocker::LoopShapeNotVectorisable,
            standing: Standing::Candidate,
            detail,
        }
    }

    /// A `while` that is not a counted one: the journal files nothing for it.
    pub(super) fn not_a_counted_while() -> Self {
        Self {
            standing: Standing::NotACandidate,
            ..Self::shape(NOT_A_COUNTED_WHILE)
        }
    }

    /// The loop's pattern names no single induction.
    pub(super) fn names_no_induction() -> Self {
        Self {
            blocker: Blocker::LoopNamesNoInduction,
            standing: Standing::Candidate,
            detail: PATTERN_DESTRUCTURES_ITERATION,
        }
    }

    /// No fresh `LocalId` could be minted. Named apart from a shape refusal so
    /// the journal does not send a reader after a loop shape that was never the
    /// problem.
    pub(super) fn exhausted() -> Self {
        Self {
            blocker: Blocker::LocalIdSpaceExhausted,
            standing: Standing::Candidate,
            detail: LOCAL_ID_SPACE_EXHAUSTED,
        }
    }

    /// The plan names something the description does not hold: the two doors
    /// disagree, which the engine's own checks make unreachable.
    pub(super) fn inconsistent() -> Self {
        Self::of(Reason::MalformedDescription)
    }

    /// The journal's words for an engine reason.
    pub(super) fn of(reason: Reason) -> Self {
        match reason {
            Reason::TripCountBelowVectorFloor => Self {
                blocker: Blocker::TripCountBelowVectorFloor,
                standing: Standing::Candidate,
                detail: "no lane width this target executes fills the trip count",
            },
            Reason::StartNotNonNegativeLiteral => Self {
                blocker: Blocker::LoopStartNotANonNegativeLiteral,
                standing: Standing::Candidate,
                detail: "a guard is owed and the loop does not start at a non-negative literal, \
                         so one check against the end of the span cannot stand for it",
            },
            Reason::BoundWrittenByLoop => Self {
                blocker: Blocker::BoundNotLoopInvariant,
                standing: Standing::Candidate,
                detail: "the body writes a local a loop bound reads, which the residual \
                         re-reads after the fold writes it",
            },
            Reason::Unsupported(Unsupported::Flag) => Self {
                blocker: Blocker::FlagNotATest,
                standing: Standing::Candidate,
                detail: Self::unsupported(Unsupported::Flag),
            },
            Reason::Unsupported(what) => Self::shape(Self::unsupported(what)),
            Reason::MalformedDescription => Self::shape("the loop's description was inconsistent"),
            Reason::NoEffect => {
                Self::shape("the body neither stores into a buffer nor reduces into a local")
            }
            Reason::BoundNotDuplicable => Self::shape(
                "a bound is not a literal, a local or a parameter, so it cannot be re-read once per shape",
            ),
            Reason::InductionUsedAsValue => {
                Self::shape("the induction is used as a value, and a lane's value of it differs")
            }
            Reason::AccumulatorRead => {
                Self::shape("an accumulator is read inside the folded expression")
            }
            Reason::IndexDoesNotMove => {
                Self::shape("an index does not change with the induction")
            }
            Reason::NonUnitStride => Self::shape(
                "an index advances by a distance no record spans, or a store is not at the \
                 induction's own element",
            ),
            Reason::OffsetNotConstant => {
                Self::shape("an index is a runtime distance from the induction")
            }
            Reason::StoreNotAtInduction => {
                Self::shape("a store is not at the induction's own index")
            }
            Reason::MayTrap => Self::shape(
                "an integer division by something other than a safe literal could trap on a lane the scalar loop skips",
            ),
            Reason::BitwiseOnFloat => Self::shape("a bitwise operator over float lanes"),
            Reason::RemainderOnFloat => Self::shape(
                "a remainder over float lanes has no vector instruction: it becomes one library call per lane",
            ),
            Reason::ShiftCountVaries => Self::shape(
                "a shift's count is not the same in every lane, and a per-lane shift has no \
                 cheap vector form on every target",
            ),
            Reason::ConversionWithoutPackedForm => Self::shape(
                "a conversion with no packed instruction on the baseline target (a float into an \
                 integer, or a 64-bit or unsigned 32-bit integer into a float) would run one \
                 scalar conversion per lane",
            ),
            Reason::MixedLanes => Self::shape("an operation's operands are in different lanes"),
            Reason::MaskExpected => Self::shape(
                "a conditional value's condition, or an operand of `&&` / `||` / `!`, is not a \
                 test of the lanes: a comparison, a joined or negated one, or a `bool` bound to one",
            ),
            Reason::MaskUsedAsValue => Self {
                blocker: Blocker::MaskReadAsValue,
                standing: Standing::Candidate,
                detail: "a comparison, or a `bool` bound to one, is read as a number: a mask \
                         has no lane value, only a condition reads it",
            },
            Reason::MaskWidthMismatch => Self::shape(
                "a comparison's lanes are not as wide as the values it selects between, or as \
                 the comparison it is joined with or negated from",
            ),
            Reason::SpeculatedLoadUnreached => Self {
                blocker: Blocker::ClauseReadsPlaceNothingElseReads,
                standing: Standing::Candidate,
                detail: "a conditional arm, or the right clause of `&&` / `||`, loads from a \
                         place nothing else in the iteration reads",
            },
            Reason::TooLarge => Self::shape("the body is too large to walk within the bound"),
            Reason::TemporaryNotDefined => {
                Self::shape("a temporary is read before its `let`, or defined twice")
            }
            Reason::AccumulatorReducedTwice => {
                Self::shape("two statements fold into one accumulator")
            }
            Reason::BitwiseReductionOnFloat => Self::shape("a bitwise reduction over float lanes"),
            Reason::FloatReassociation => Self::shape(
                "a float reduction reassociates, and the function has not opted into `@fp(fast)`",
            ),
            Reason::LoopCarriedDependence => Self::shape(
                "a load reads what an earlier iteration stores, or what a later one overwrites",
            ),
            Reason::LaneNotVectorisable => Self::shape("the element type has no vector lane form"),
            Reason::InterleaveOffsetOutsideStride => Self::shape(
                "an index that advances by a record's width names an element outside the record",
            ),
            Reason::InterleaveGroupHasGap => Self::shape(
                "the body reads some elements of a record and not all, so a wide read would \
                 touch elements the scalar loop never does",
            ),
            Reason::InterleavedBufferMayBeWritten => Self::shape(
                "a buffer read a record at a time may be the one the body writes, and nothing \
                 proves the two apart",
            ),
        }
    }

    fn unsupported(what: Unsupported) -> &'static str {
        match what {
            Unsupported::Expression => {
                "the body holds an expression the rewrite has no lane form for"
            }
            Unsupported::Operator => "the body holds an operator with no lane-wise form",
            Unsupported::CheckedArithmetic => {
                "an integer operation traps on overflow and neither wraps nor is proven in range"
            }
            Unsupported::Call => "the body calls a function",
            Unsupported::Statement => {
                "the body holds a statement other than a `let`, a same-index store, a \
                 conditional store or a reduction"
            }
            Unsupported::ElementType => "an element type has no vector lane form",
            Unsupported::Index => "an index is not the induction plus a literal",
            Unsupported::Flag => {
                "a `bool` read as a test is reassigned, bound to something no comparison \
                 computes, or one value for every lane"
            }
        }
    }
}
