//! The domain of an `align` operand, the refusal outside it, and the ceiling on
//! what one may claim.

use crate::builder::{IrError, IrResult};

/// The refusal an `align` operand outside LLVM's domain earns — a non-zero
/// power of two no larger than `2^32`. Worded beside the rule that pronounces
/// it, so the declaration, the call-site and the allocator doors that share it
/// cannot drift apart.
pub(crate) const ERR_ALIGN_DOMAIN: &str =
    "align(n): n must be a non-zero power of two, at most 2^32";

/// LLVM's ceiling on an `align` operand: alignments are stored as an
/// exponent, so `1 << 32` is the largest expressible value.
pub(super) const MAX_ALIGN: u64 = 1 << 32;

/// The ceiling on what emitted code may claim about an address it did not
/// itself place: the fundamental alignment (`alignof(max_align_t)`) of the
/// 64-bit targets this back end emits for, which is what a general-purpose
/// allocator on them returns. Raising it is a claim about the allocators a
/// front end links against, not an edit to a constant.
pub const MAX_CLAIMABLE_ALIGN: u32 = 16;

/// The alignment an address may be claimed to have, given the one its type asks
/// for: `n`, capped at [`MAX_CLAIMABLE_ALIGN`].
///
/// An `f64x4` asks for 32 and `malloc` hands back 16; LLVM lowers a load or
/// store claiming 32 to an aligned move, which faults on exactly that storage.
/// An address that really is wider — an alloca, a global — loses the claim and
/// nothing else: an aligned and an unaligned move cost the same here.
pub(crate) fn claimable_align<N: From<u32> + Ord>(n: N) -> N {
    n.min(N::from(MAX_CLAIMABLE_ALIGN))
}

/// An alignment a front end *proved* for one address, narrowed to what may be
/// claimed about it.
///
/// The ways to hold one are [`Self::claim`], which refuses an operand LLVM
/// cannot represent; [`Self::from_exponent`], total over an exponent; and
/// [`Self::from_abi_alignment`], the total projection of a data layout's ABI
/// alignment — every one caps with [`claimable_align`]. So an access emitted through
/// [`FnBuilder::load_aligned_to`](crate::ir::FnBuilder::load_aligned_to) cannot
/// state more than any allocator on these targets returns, however large the
/// proof it was handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProvenAlignment {
    bytes: u32,
}

impl ProvenAlignment {
    /// The claim for an address proven to be a multiple of `bytes`.
    ///
    /// # Errors
    /// [`IrError::Shape`] when `bytes` is not a non-zero power of two — an
    /// `align` operand LLVM rejects at `verify()`, refused here at the claim.
    pub fn claim(bytes: u32) -> IrResult<Self> {
        require_representable_align(u64::from(bytes))?;
        Ok(Self {
            bytes: claimable_align(bytes),
        })
    }

    /// The claim for an alignment a module's data layout reported for a type —
    /// the ABI alignment that decides a parameter's `align` operand.
    ///
    /// Total and conservative. An ABI alignment is a non-zero power of two, so
    /// a real layout never reaches the refusal: the trivial `0` / `1` LLVM
    /// already assumes states nothing and yields `None`, and a value outside the
    /// representable domain — which a layout does not produce — is left
    /// unstated rather than fabricated, the direction that cannot over-claim.
    #[must_use = "`None` means no alignment is stated"]
    pub fn from_abi_alignment(align: u64) -> Option<Self> {
        if align <= 1 {
            return None;
        }
        Self::claim(u32::try_from(align).ok()?).ok()
    }

    /// The claim for an address proven to be a multiple of `2^exponent`.
    ///
    /// Total, for a front end whose proof is already a closed set of powers of
    /// two: the exponent is clamped so the shift cannot overflow, and the result
    /// is capped by [`claimable_align`] like every other claim.
    pub fn from_exponent(exponent: u32) -> Self {
        Self {
            bytes: claimable_align(1u32 << exponent.min(31)),
        }
    }

    /// The alignment, in bytes, the access will state.
    pub fn bytes(self) -> u32 {
        self.bytes
    }
}

/// `true` when `n` is an `align` operand LLVM can represent.
///
/// The domain [`ProvenAlignment::claim`] mints through: a claim is a non-zero
/// power of two no larger than `2^32`, and nothing else.
pub(crate) fn align_is_representable(n: u64) -> bool {
    n != 0 && n.is_power_of_two() && n <= MAX_ALIGN
}

/// Refuse an `align` operand LLVM cannot represent.
///
/// `align 0` and `align 3` are not "conservative alignments" — LLVM requires
/// a non-zero power of two and rejects anything else at `verify()`, i.e.
/// after the whole module is built and far from the site that computed the
/// number. Checking here turns a late verifier abort into a typed error at
/// the stamping site. (An alignment that is well-formed but *overstated*
/// remains the caller's obligation: it is UB at the first misaligned access
/// and nothing structural can catch it.)
pub(super) fn require_representable_align(n: u64) -> IrResult<()> {
    if !align_is_representable(n) {
        return Err(IrError::shape_detail(ERR_ALIGN_DOMAIN, format!("got {n}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cap narrows and never widens. Widening is the failure that has no
    /// symptom until it faults: an `align 16` raised over a byte buffer states
    /// a promise about an odd address, and LLVM is entitled to act on it.
    #[test]
    fn test_claimable_align_never_raises_a_claim() {
        for n in [1u32, 2, 4, 8, 16] {
            assert_eq!(claimable_align(n), n, "{n} is already claimable");
        }
    }

    /// And it does narrow, for every alignment past what a general-purpose
    /// allocator on these targets returns — a SIMD lane's own width being the
    /// one that reaches here.
    #[test]
    fn test_claimable_align_caps_what_no_allocation_provides() {
        for n in [32u32, 64, 128, 256, 4096] {
            assert_eq!(
                claimable_align(n),
                MAX_CLAIMABLE_ALIGN,
                "{n} is past what any tier hands back"
            );
        }
    }

    /// Idempotent, which is what makes applying it at more than one door
    /// harmless: the load path and the attribute path both call it, and a
    /// second application must not shrink a claim further.
    #[test]
    fn test_claimable_align_is_idempotent() {
        for n in [1u32, 8, 16, 32, 1024] {
            assert_eq!(claimable_align(claimable_align(n)), claimable_align(n));
        }
    }

    /// A claim is minted only from a representable alignment, and never above
    /// the ceiling: a proof of 64 states 16, and a non-power-of-two states
    /// nothing at all.
    #[test]
    fn test_proven_alignment_claim_is_capped_and_refuses_non_powers() {
        for n in [1u32, 2, 4, 8, 16] {
            assert_eq!(
                ProvenAlignment::claim(n).map(ProvenAlignment::bytes).ok(),
                Some(n)
            );
        }
        for n in [32u32, 64, 4096] {
            assert_eq!(
                ProvenAlignment::claim(n).map(ProvenAlignment::bytes).ok(),
                Some(MAX_CLAIMABLE_ALIGN),
                "{n} is past what any tier hands back"
            );
        }
        for n in [0u32, 3, 6, 12, 24] {
            assert!(
                ProvenAlignment::claim(n).is_err(),
                "{n} is no align operand"
            );
        }
    }

    /// The ceiling is itself a representable `align` operand — a power of two
    /// LLVM accepts. A cap LLVM would refuse turns every over-aligned access
    /// into a refusal instead of a narrowed claim.
    #[test]
    fn test_the_ceiling_is_a_representable_align_operand() {
        assert!(align_is_representable(u64::from(MAX_CLAIMABLE_ALIGN)));
        assert!(MAX_CLAIMABLE_ALIGN.is_power_of_two());
    }

    /// The cap is below the domain bound, so narrowing can never produce a
    /// value the domain check would reject.
    #[test]
    fn test_the_ceiling_is_inside_the_align_domain() {
        assert!(u64::from(MAX_CLAIMABLE_ALIGN) <= MAX_ALIGN);
    }
}
