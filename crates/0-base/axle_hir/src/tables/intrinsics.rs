//! `IntrinsicLowering` — the faithful-libm-symbol → `@llvm` intrinsic table.
//!
//! A handful of libm symbols are 1:1 IEEE-754 operations whose LLVM intrinsic
//! is a correctness-preserving identity (same result, same rounding, no errno
//! contract a real program observes). When a `@link`-bound `extern "C" fn` names
//! one and declares the variant's float width, sema stamps the matching variant
//! on the function and codegen emits the `@llvm.<op>.{f32,f64}` intrinsic
//! instead of a `call @<sym>` into libm.
//!
//! The table lives apart from the `HirFunction` it is stamped on: the symbols it
//! keys on are `axle_common::abi::libm_symbol`'s, and this is the one place the
//! symbol → intrinsic mapping is read, so the whole whitelist reads in one
//! screen.

use axle_common::abi::libm_symbol;

/// A direct-to-`@llvm` lowering for a faithful libm binding.
///
/// One variant per entry of the table above, stamped on the `extern "C" fn` by
/// sema — the criterion is the `//!`'s.
///
/// The payoff is one native instruction in the hot loop (`sqrtsd`, `andpd` for
/// `fabs`, …) instead of a call into the math library; `clang` / `gcc` / `rustc`
/// perform the same substitution.
///
/// Scope is deliberately narrow: only the faithful, single-argument
/// rounding / sign / root operations — in `f64`, plus the `f32` `floor` and
/// `ceil` that an `f32` rounding-to-integer converts from directly. The
/// transcendental symbols (`sin` / `exp` / `pow` / …) are excluded — their `@llvm.*` forms
/// still lower to a libm call *and* carry a different precision contract, so
/// there is no speed win and a real risk of semantic drift. Their
/// declaration's memory effect is sema's `purity` stamp, not this table's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum IntrinsicLowering {
    /// `sqrt` → `@llvm.sqrt.f64`.
    Sqrt,
    /// `fabs` → `@llvm.fabs.f64`.
    Fabs,
    /// `floor` → `@llvm.floor.f64`.
    Floor,
    /// `ceil` → `@llvm.ceil.f64`.
    Ceil,
    /// `trunc` → `@llvm.trunc.f64`.
    Trunc,
    /// `floorf` → `@llvm.floor.f32`.
    FloorF32,
    /// `ceilf` → `@llvm.ceil.f32`.
    CeilF32,
}

impl IntrinsicLowering {
    /// Whether the lowering computes in `f32` (its operand and result are
    /// `f32`) rather than `f64`. A binding qualifies for the variant only when
    /// its declared parameter and return types are of that width.
    pub fn is_single_precision(self) -> bool {
        match self {
            Self::FloorF32 | Self::CeilF32 => true,
            Self::Sqrt | Self::Fabs | Self::Floor | Self::Ceil | Self::Trunc => false,
        }
    }

    /// Classify the symbol an `extern "C" fn`'s `@link` names into a faithful
    /// `@llvm` intrinsic, or `None` when the symbol is not one of the
    /// whitelisted 1:1 operations (which keeps the normal `call @<sym>`
    /// libm path).
    pub fn for_symbol(symbol: &str) -> Option<Self> {
        match symbol {
            libm_symbol::SQRT => Some(Self::Sqrt),
            libm_symbol::FABS => Some(Self::Fabs),
            libm_symbol::FLOOR => Some(Self::Floor),
            libm_symbol::CEIL => Some(Self::Ceil),
            libm_symbol::TRUNC => Some(Self::Trunc),
            libm_symbol::FLOORF => Some(Self::FloorF32),
            libm_symbol::CEILF => Some(Self::CeilF32),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The symbols the whitelist lowers, as `libm_symbol` names them.
    const LOWERED: [&str; 7] = [
        libm_symbol::SQRT,
        libm_symbol::FABS,
        libm_symbol::FLOOR,
        libm_symbol::CEIL,
        libm_symbol::TRUNC,
        libm_symbol::FLOORF,
        libm_symbol::CEILF,
    ];

    /// The lowering whitelist and `libm_symbol`'s memory-effect list name the
    /// same seven symbols: each lowered one claims no memory effect, and none of
    /// the errno-only routines is lowered.
    #[test]
    fn test_for_symbol_lowers_exactly_the_effect_free_libm_roots() {
        for symbol in LOWERED {
            assert!(IntrinsicLowering::for_symbol(symbol).is_some(), "{symbol}");
            assert!(libm_symbol::claims_no_memory_effect(symbol), "{symbol}");
        }
        for symbol in libm_symbol::ERRNO_ONLY {
            assert!(IntrinsicLowering::for_symbol(symbol).is_none(), "{symbol}");
        }
    }
}
