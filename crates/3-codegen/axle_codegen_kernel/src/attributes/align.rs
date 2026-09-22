//! The domain of an `align` operand, the refusal outside it, and the ceiling on
//! what one may claim.

use crate::builder::{IrError, IrResult};

/// LLVM's ceiling on an `align` operand: alignments are stored as an
/// exponent, so `1 << 32` is the largest expressible value.
pub(super) const MAX_ALIGN: u64 = 1 << 32;

/// The ceiling on what emitted code may claim about an address it did not
/// itself place: the fundamental alignment (`alignof(max_align_t)`) of the
/// 64-bit targets this back end emits for, which is what a general-purpose
/// allocator on them returns. Raising it is a claim about the allocators a
/// front end links against, not an edit to a constant.
pub const MAX_CLAIMABLE_ALIGN: u32 = 16;

/// The refusal an out-of-domain `align` operand earns, worded once for the
/// declaration and call-site forms.
pub(crate) const ERR_ALIGN_DOMAIN: &str =
    "align(n): n must be a non-zero power of two, at most 2^32";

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

/// `true` when `n` is an `align` operand LLVM can represent.
///
/// The predicate half of [`require_representable_align`], exposed so a
/// caller holding a whole attribute set as data ([`crate::annotate::FnAttrPlan`]) can
/// screen every operand *before* attaching the first one, instead of
/// discovering the bad one mid-application.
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
