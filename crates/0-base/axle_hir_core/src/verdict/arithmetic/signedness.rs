//! What sema proved about the sign of a range's bounds and about the operand
//! of a narrowing cast.

/// Decision for the bounds of a `lo..hi` / `lo..=hi` expression.
/// Picks ULT/ULE vs SLT/SLE for the loop's bounds compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum RangeSignedness {
    /// Both bounds proven ≥ 0 — codegen emits the unsigned
    /// predicate so the comparison feeds SCEV correctly.
    BothNonNeg,
    /// Default — at least one bound may be negative; codegen emits
    /// the signed predicate.
    #[default]
    MixedSigned,
}

/// What sema proved about a **narrowing** integer cast's operand.
///
/// Stamped by `axle_sema_passes::hir_analyses::range` (a value premise) and by the
/// relational width stamp on `HirCastExpr::narrowing_fit`, and read by
/// `axle_codegen`'s `expr::casts`, which turns the proven case into LLVM's
/// `trunc nsw`. The value it unlocks is not in the cast itself but in the round
/// trip a narrow API forces on its callers, `sext (trunc x)`: sema's
/// `narrowing_roundtrip` drops the pair from the tree on this witness, because
/// LLVM does not fold it from the flag.
///
/// **Which way the error runs, and it is asymmetric here.** A missing stamp
/// costs the fold — a truncation and a sign-extension per call. A *wrong* stamp
/// is undefined behaviour: LLVM takes the flag as a promise and the truncated
/// value becomes poison for every use when the promise is false. So the stamp is
/// written only from a non-⊥ interval that provably fits the target width, and
/// the default is [`Self::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum NarrowingFit {
    /// Nothing proven — emit the plain truncation. The default, and the answer
    /// for every non-narrowing cast kind.
    #[default]
    Unknown,
    /// The operand's proven range fits the target width, so the narrowing keeps
    /// the signed value: `sext (trunc x) == x`, which is `nsw`.
    ///
    /// Only the signed reading is stamped. `nuw` would additionally need the
    /// operand proven non-negative, and no `zext` of a truncation is folded: an
    /// unsigned reading of the operand is not modelled here, so the truncation
    /// of an unsigned value carries no flag at all and keeps the plain
    /// truncation. An unsigned fit wants its own variant rather than a second
    /// reading of this one.
    SignedValue,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_range_signedness_defaults_to_mixed_signed() {
        assert_eq!(RangeSignedness::default(), RangeSignedness::MixedSigned);
    }

    #[test]
    fn test_range_signedness_witnesses_are_distinct() {
        assert_ne!(RangeSignedness::BothNonNeg, RangeSignedness::MixedSigned);
    }
}
