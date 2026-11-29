//! The fixed words of the auto-vectoriser's refusals: each refusal once.
//!
//! Entry: none; constants only. Exit: a refusal's text is one string here, so
//! the site that raises it and the test that reads it cannot drift.

/// The statement is not the `for … of` form this pass recognises.
pub(super) const NOT_A_FOR_OF_RANGE: &str = "the loop is not a `for … of` over a range";
/// The pattern binds a tuple, so the loop names no single induction to index by.
pub(super) const PATTERN_DESTRUCTURES_ITERATION: &str =
    "the pattern destructures the iteration value";
/// The iterable is not a range the pass can count lanes over.
pub(super) const NOT_A_RANGE: &str = "the loop iterates something other than a range";
/// A range bound cannot be duplicated across the main loop and the tail.
pub(super) const BOUND_NOT_PURE: &str =
    "a bound is not a literal, a local or a parameter, so it cannot be re-read once per shape";

/// The element type has no SIMD lane type to build a vector of.
pub(super) const NO_VECTOR_LANE_FOR_ELEMENT: &str = "the element type has no vector lane form";
/// No lane width the target executes is filled by the trip count.
pub(super) const NO_LANE_WIDTH_FILLS_TRIP_COUNT: &str =
    "no lane width this target executes fills the trip count";
/// A precheck bounds the span from above only, so `lo` must be a non-negative literal.
pub(super) const PRECHECK_BOUNDS_ABOVE_ONLY: &str =
    "a precheck bounds the span from above only, so the loop must start at a non-negative literal";

/// The body is not the single `d[i] = <expression>` store the element-wise form needs.
pub(super) const BODY_NOT_SINGLE_INDEX_STORE: &str = "the body is not one `d[i] = <expression>`";
/// The store's target is not an indexed buffer.
pub(super) const DESTINATION_NOT_INDEXED: &str = "the assignment target is not an indexed buffer";
/// The store is indexed by something other than the induction, so the lanes
/// would not be independent.
pub(super) const DESTINATION_NOT_INDEXED_BY_INDUCTION: &str =
    "the destination is not indexed by the loop's own iteration variable";
/// The destination is a fixed `T[N]`, whose value is the storage itself.
pub(super) const DESTINATION_IS_FIXED_ARRAY: &str =
    "the destination is a fixed-size array, which is the storage itself";
/// The destination's element type is not an indexable element.
pub(super) const DESTINATION_ELEMENT_UNREADABLE: &str =
    "the destination's element type could not be read";
/// The store's right-hand side is not an expression `build_vec` rebuilds from
/// same-index loads.
pub(super) const RHS_NOT_A_SAME_INDEX_REBUILD: &str =
    "the right-hand side is not a same-index rebuild";

/// The iterable's type is not a range carrying its counter element type.
pub(super) const NO_COUNTER_TYPE_ON_RANGE: &str = "the range carries no counter type";
/// The body is not the single `acc = <expression>` assignment the reduction form needs.
pub(super) const BODY_NOT_SINGLE_ACCUMULATOR_ASSIGN: &str =
    "the body is not one `acc = <expression>` assignment";
/// The assignment's target is not a scalar local to accumulate into.
pub(super) const ACCUMULATOR_NOT_A_LOCAL: &str = "the accumulator is not a local";
/// The accumulator's new value is not an arithmetic expression.
pub(super) const ASSIGNMENT_VALUE_NOT_ARITHMETIC: &str =
    "the assignment's value is not an arithmetic operation";
/// The accumulator is folded with an operator other than `+`.
pub(super) const ACCUMULATOR_OPERATOR_NOT_PLUS: &str = "the accumulator operator is not `+`";
/// An integer sum that traps on overflow cannot fold in lanes: the lane sums wrap,
/// and the element that overflowed the exact running sum is not visible in the lane sums.
pub(super) const CHECKED_SUM_CANNOT_FOLD_IN_LANES: &str =
    "the sum traps on overflow and neither wraps nor is proven in range";
/// A float sum reassociates when the lanes fold, and the function has not opted
/// into `@fp(fast)`.
pub(super) const FLOAT_SUM_REASSOCIATES_WITHOUT_FAST: &str =
    "a float sum reassociates, and the function has not opted into `@fp(fast)`";
/// The `+`'s operands are not one bare accumulator read and one addend.
pub(super) const EXACTLY_ONE_OPERAND_READS_ACCUMULATOR: &str =
    "exactly one operand of `+` must be a bare read of the accumulator";
/// The addend reads the accumulator, which changes each iteration, so it cannot be splatted.
pub(super) const ADDEND_READS_ACCUMULATOR: &str = "the addend reads the accumulator";
/// The addend is not an expression `build_vec` rebuilds from same-index loads.
pub(super) const ADDEND_NOT_A_SAME_INDEX_REBUILD: &str = "the addend is not a same-index rebuild";
/// The accumulator is also a loop bound, which the residual re-reads after the
/// fold writes it.
pub(super) const ACCUMULATOR_IS_A_LOOP_BOUND: &str =
    "the accumulator is also a loop bound, which the residual re-reads after the fold writes it";

/// The function has no fresh `LocalId` left for the rewrite's own induction or accumulator.
pub(super) const LOCAL_ID_SPACE_EXHAUSTED: &str = "the function has no local id left to mint";
