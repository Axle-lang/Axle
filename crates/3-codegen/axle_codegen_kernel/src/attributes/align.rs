//! The domain of an `align` operand, and the refusal outside it.

use crate::builder::{IrError, IrResult};

/// LLVM's ceiling on an `align` operand: alignments are stored as an
/// exponent, so `1 << 32` is the largest expressible value.
pub(super) const MAX_ALIGN: u64 = 1 << 32;

/// The refusal an out-of-domain `align` operand earns, worded once for the
/// declaration and call-site forms.
pub(crate) const ERR_ALIGN_DOMAIN: &str =
    "align(n): n must be a non-zero power of two, at most 2^32";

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
