//! Whether an integer `+` or `-` can leave the range of its width.
//!
//! Carried by [`crate::HirArithBinary`]; written by `axle_sema`'s
//! `loop_bounds_hoist` on the root of the index of an access its precheck
//! covers, read by codegen's arithmetic lowering to set LLVM's `nsw` / `nuw`.

use serde::{Deserialize, Serialize};

/// What is proven about the overflow of one integer operation.
///
/// Axle arithmetic wraps, so an operation carries no overflow flag by default:
/// a flag the proof does not back turns an overflow into `poison`, and a branch
/// on `poison` is undefined behaviour. The default is therefore the absence of
/// a claim.
///
/// A claim is about the operation on its operands, not about the value it
/// forms: a hoisted precheck proves the formed index lies in `[0, 2^(bits−1))`,
/// and that alone licenses nothing, since a wrapped sum can land in range
/// (`-120 - 20` is `116` in 8 bits). What turns the range into a claim is the
/// sign of the operands — an addition whose one operand is non-negative and
/// whose result is non-negative cannot have overflowed. The writer states the
/// rule per operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ArithExactness {
    /// Nothing proven: the operation wraps, as the language defines it.
    #[default]
    Wrapping,
    /// The signed result is exact: `nsw` holds.
    NoSignedWrap,
    /// Both the signed and the unsigned results are exact: `nsw` and `nuw`
    /// hold.
    NoWrap,
}
