//! [`VectorMath`] — the libm-symbol → vector-kernel table.
//!
//! The runtime carries some libm routines a second time, written over whole
//! vectors. When a primitive method resolves to the stdlib function that
//! forwards to one of them (`x.sin()` on an `f32`), sema stamps the routine on
//! the call; codegen, lowering that call inside a function that relaxed its
//! floating point, calls the routine itself and offers the loop vectoriser the
//! kernels this table names.
//!
//! A kernel answers within a few units in the last place of the scalar
//! routine and not bit for bit, which is why the offer is limited to a
//! function that asked for relaxed arithmetic: a loop would otherwise compute
//! its vector iterations and its scalar remainder to two different roundings.
//!
//! The methods it keys on are `axle_common::abi::stdlib_math`'s, the routines
//! `axle_common::abi::libm_symbol`'s, and the kernel names are built by
//! `axle_common::abi::symbol`, so this is the one place the method → routine →
//! kernel mapping is read.

use axle_common::abi::{libm_symbol, stdlib_math, symbol};

/// Lanes of the `f32` kernels: one 128-bit register, the width every x86-64
/// target has.
const F32_LANES: u32 = 4;

/// Width of an `f32` lane, in bits.
const F32_BITS: u32 = 32;

/// The lane type's name inside a kernel symbol.
const F32_TAG: &str = "f32";

/// The float type of a routine's lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorLane {
    /// Single precision.
    F32,
}

impl VectorLane {
    /// Width of one lane, in bits.
    pub fn bits(self) -> u32 {
        match self {
            Self::F32 => F32_BITS,
        }
    }
}

/// A libm routine the runtime also carries as a vector kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorMath {
    /// `sinf`.
    SinF32,
    /// `cosf`.
    CosF32,
}

impl VectorMath {
    /// Every routine with a kernel.
    pub const ALL: &'static [Self] = &[Self::SinF32, Self::CosF32];

    /// The routine the stdlib function `method` forwards to, or `None` when
    /// the runtime carries no kernel for it. `method` is the name a primitive
    /// method resolves to (`primitive_methods::numeric_method`).
    pub fn of_method(method: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|routine| routine.method_symbol() == method)
    }

    /// The stdlib function a primitive method resolves to for this routine.
    pub fn method_symbol(self) -> &'static str {
        match self {
            Self::SinF32 => stdlib_math::F32_SIN,
            Self::CosF32 => stdlib_math::F32_COS,
        }
    }

    /// The scalar routine's link symbol.
    pub fn scalar_symbol(self) -> &'static str {
        match self {
            Self::SinF32 => libm_symbol::SINF,
            Self::CosF32 => libm_symbol::COSF,
        }
    }

    /// The lane counts the runtime carries a kernel for, narrowest first.
    pub fn lane_counts(self) -> &'static [u32] {
        match self {
            Self::SinF32 | Self::CosF32 => &[F32_LANES],
        }
    }

    /// The float type of one lane.
    pub fn lane(self) -> VectorLane {
        match self {
            Self::SinF32 | Self::CosF32 => VectorLane::F32,
        }
    }

    /// Width of one lane, in bits.
    pub fn lane_bits(self) -> u32 {
        self.lane().bits()
    }

    /// The link symbol of the kernel over `lanes` lanes.
    pub fn kernel_symbol(self, lanes: u32) -> String {
        let operation = match self {
            Self::SinF32 => "sin",
            Self::CosF32 => "cos",
        };
        symbol::simd_math_symbol(operation, F32_TAG, lanes)
    }

    /// The link symbol of every kernel the runtime carries.
    pub fn kernel_symbols() -> impl Iterator<Item = String> {
        Self::ALL.iter().flat_map(|routine| {
            routine
                .lane_counts()
                .iter()
                .map(|lanes| routine.kernel_symbol(*lanes))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_of_method_names_the_single_precision_sine_and_cosine() {
        assert_eq!(
            VectorMath::of_method(stdlib_math::F32_SIN),
            Some(VectorMath::SinF32)
        );
        assert_eq!(
            VectorMath::of_method(stdlib_math::F32_COS),
            Some(VectorMath::CosF32)
        );
    }

    /// The double-precision methods have no kernel: naming one would hand the
    /// vectoriser a routine of the wrong lane type.
    #[test]
    fn test_of_method_refuses_a_method_without_a_kernel() {
        assert_eq!(VectorMath::of_method(stdlib_math::F64_SIN), None);
        assert_eq!(VectorMath::of_method(stdlib_math::F32_TAN), None);
    }

    /// The memory effect a call to the routine is declared with rests on this.
    #[test]
    fn test_every_routine_is_one_whose_only_effect_is_errno() {
        for routine in VectorMath::ALL {
            assert!(libm_symbol::claims_no_memory_effect(
                routine.scalar_symbol()
            ));
        }
    }

    #[test]
    fn test_kernel_symbols_lists_one_per_routine_and_lane_count() {
        let symbols: Vec<String> = VectorMath::kernel_symbols().collect();
        assert_eq!(symbols, ["__axle_simd_sin_f32x4", "__axle_simd_cos_f32x4"]);
    }
}
