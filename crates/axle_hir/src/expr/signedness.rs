//! Signedness witnesses stamped on index / range expressions by
//! sema, read by codegen to pick between `zext` / `sext` widenings
//! and unsigned / signed integer comparisons.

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

/// Decision for the runtime bounds guard codegen emits before an
/// `arr[i]` GEP. Stamped by `bounds::check_index_access` at lowering
/// (the only point the `BoundsScope` range info is live), read by
/// codegen. Mirrors the sema-decides-codegen-transcribes idiom of
/// [`crate::MallocRuntimeCheck`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum BoundsCheckPolicy {
    /// Conservative default — codegen emits `icmp uge idx, N → trap`
    /// against a statically-known length `N`. A missed elision only
    /// adds a redundant check, never UB.
    #[default]
    Checked,
    /// Sema proved `0 ≤ idx < N` against the live range scope —
    /// codegen emits the bare GEP, no guard.
    Elided,
}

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
    fn test_bounds_check_policy_defaults_to_checked() {
        assert_eq!(BoundsCheckPolicy::default(), BoundsCheckPolicy::Checked);
    }

    #[test]
    fn test_range_signedness_defaults_to_mixed_signed() {
        assert_eq!(RangeSignedness::default(), RangeSignedness::MixedSigned);
    }

    #[test]
    fn test_signedness_witnesses_are_distinct() {
        assert_ne!(IndexSignedness::KnownNonNeg, IndexSignedness::Signed);
        assert_ne!(BoundsCheckPolicy::Checked, BoundsCheckPolicy::Elided);
        assert_ne!(RangeSignedness::BothNonNeg, RangeSignedness::MixedSigned);
    }
}
