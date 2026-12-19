//! Names of the values and compares `T::from(x)` and `T::clamp(x)` emit.

/// The compare that finds a value under the target's floor.
pub const LL_CONVERT_BELOW: &str = "convert.below";
/// The compare that finds a value over the target's ceiling.
pub const LL_CONVERT_ABOVE: &str = "convert.above";
/// Either bound missed.
pub const LL_CONVERT_MISS: &str = "convert.miss";
/// The value fits the target: no bound missed.
pub const LL_CONVERT_FITS: &str = "convert.fits";
/// The operand at the target's width.
pub const LL_CONVERT_VALUE: &str = "convert.value";
/// The floor chosen in place of a value under it.
pub const LL_CONVERT_CLAMP_LOW: &str = "convert.clamp.low";
/// The ceiling chosen in place of a value over it.
pub const LL_CONVERT_CLAMP_HIGH: &str = "convert.clamp.high";
/// A float operand read at double precision, where every compare is exact.
pub const LL_CONVERT_FLOAT_WIDE: &str = "convert.float.wide";
/// An integer no greater than the last Unicode code point.
pub const LL_CONVERT_CODEPOINT_RANGE: &str = "convert.codepoint.range";
/// An integer at or above the first surrogate.
pub const LL_CONVERT_SURROGATE_FROM: &str = "convert.codepoint.surrogate_from";
/// An integer at or below the last surrogate.
pub const LL_CONVERT_SURROGATE_TO: &str = "convert.codepoint.surrogate_to";
/// An integer inside the surrogate block.
pub const LL_CONVERT_SURROGATE: &str = "convert.codepoint.surrogate";
/// An integer outside the surrogate block.
pub const LL_CONVERT_NOT_SURROGATE: &str = "convert.codepoint.not_surrogate";
/// An integer that is a Unicode scalar value.
pub const LL_CONVERT_CODEPOINT: &str = "convert.codepoint";
/// A float at or above the target's floor.
pub const LL_CONVERT_FLOAT_FROM_FLOOR: &str = "convert.float.from_floor";
/// A float below the first value past the target's ceiling.
pub const LL_CONVERT_FLOAT_BELOW_CEILING: &str = "convert.float.below_ceiling";
/// A float inside the target's window.
pub const LL_CONVERT_FLOAT_IN_WINDOW: &str = "convert.float.in_window";
/// The integer read back as a float, to compare with the operand.
pub const LL_CONVERT_FLOAT_ROUND_TRIP: &str = "convert.float.round_trip";
/// The float has no fraction: it equals its own integer.
pub const LL_CONVERT_FLOAT_INTEGRAL: &str = "convert.float.integral";
/// A float that names an integer the target holds.
pub const LL_CONVERT_FLOAT_EXACT: &str = "convert.float.exact";
