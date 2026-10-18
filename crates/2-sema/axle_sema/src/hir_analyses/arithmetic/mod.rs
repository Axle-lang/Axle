//! What a scalar operation may claim — its signedness, its divisor's
//! provenance, the range a value was proven to hold.
//!
//! The facts here decide an instruction, not a guard: `sdiv` against `udiv`,
//! `sext` against `zext`, whether the div-by-zero guard is dead, whether an
//! index's non-negativity is proven. A missing stamp leaves the conservative
//! instruction, except where a wrong default is the *wrong instruction* —
//! [`scalar_signedness`] is mandatory for that reason.

pub(crate) mod assume_utility;
pub(crate) mod div_guard;
pub(crate) mod float_divisor;
pub(crate) mod index_signedness;
pub(crate) mod loop_invariant_divisor;
pub(crate) mod nonneg_params;
pub(crate) mod positive_range;
pub(crate) mod scalar_signedness;
