//! Whether an index is widened as signed or unsigned on its way to an address.

/// Decision for an array index — picks `zext` vs `sext` when
/// widening the i32 index to i64 for a GEP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum IndexSignedness {
    /// Sema proved the index is ≥ 0 (literal ≥ 0, induction of a
    /// non-negative range, …). Codegen emits `zext` so SCEV /
    /// IndVarSimplify see the canonical unsigned shape.
    KnownNonNeg,
    /// Default — codegen emits `sext`. Required when the index can
    /// legitimately be negative (signed integer locals fed from
    /// arbitrary expressions).
    #[default]
    Signed,
}

#[cfg(test)]
mod tests {
    use super::*;

    // The defaults are safety-critical: an unstamped node must fall to
    // the *conservative* witness (sign-extend / emit-the-guard /
    // signed-compare). A flipped default silently produces wrong
    // widenings or drops a bounds check, so lock each one.

    #[test]
    fn test_index_signedness_defaults_to_signed() {
        assert_eq!(IndexSignedness::default(), IndexSignedness::Signed);
    }

    #[test]
    fn test_index_signedness_witnesses_are_distinct() {
        assert_ne!(IndexSignedness::KnownNonNeg, IndexSignedness::Signed);
    }
}
