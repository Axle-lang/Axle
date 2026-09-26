//! The integer width a hoisted bounds precheck forms its span in.
//!
//! Decided in sema from the widths of the values the precheck reads
//! (`axle_sema_kernel::induction::span::span_width`), carried on the HIR's
//! `HirBoundsPrecheck`, and read by codegen to pick the type it adds and
//! compares in.

use serde::{Deserialize, Serialize};

/// The width of the precheck's span arithmetic.
///
/// Every sum and product the precheck forms must be the integer it denotes,
/// or the checks compare residues instead of values. `Bits128` holds any span
/// the kernel admits; `Bits64` holds the ones whose operands are narrow enough,
/// which is most of them, and costs one register per value instead of two.
/// The default is the one that is always right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SpanWidth {
    /// The span fits a signed 64-bit integer.
    Bits64,
    /// The span needs 128 bits.
    #[default]
    Bits128,
}

impl SpanWidth {
    /// The width in bits.
    pub const fn bits(self) -> u32 {
        match self {
            SpanWidth::Bits64 => 64,
            SpanWidth::Bits128 => 128,
        }
    }
}
