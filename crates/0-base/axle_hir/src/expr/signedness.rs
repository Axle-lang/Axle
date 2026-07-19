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

/// Signedness of a scalar integer operation — the scalar counterpart of
/// the vector path's `HirType::Vec { signed }`. Stamped by sema's
/// `hir_analyses::scalar_signedness` from the operand type and read by
/// codegen (`ops::arith` / `ops::cmp` / `expr::casts`) to pick the
/// instruction where the signed and unsigned forms differ: `sdiv`/`udiv`,
/// `srem`/`urem`, the `SLT`/`SLE`/`SGT`/`SGE` vs `ULT`/`ULE`/`UGT`/`UGE`
/// order predicates, `sext`/`zext` widening, and `sitofp`/`uitofp`.
///
/// Every Axle scalar integer is signed today (`i8`..`i64`; `Bool` is `i1`
/// and `Char` a non-negative codepoint), so the stamp resolves to
/// [`ScalarSignedness::Signed`] everywhere and the emitted IR is byte for
/// byte the same as the previously hard-coded signed selection. The
/// variant exists so that the day an unsigned scalar type is introduced,
/// sema stamps [`ScalarSignedness::Unsigned`] from the operand type and
/// codegen switches instruction with no codegen-side shape decision
/// (CONV-001): the fact is decided once, in sema, and only read here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ScalarSignedness {
    /// Signed integer op — `sdiv`/`srem`, the `S*` order predicates,
    /// `sext` widening, `sitofp`. The witness every current scalar
    /// integer carries.
    #[default]
    Signed,
    /// Unsigned integer op — `udiv`/`urem`, the `U*` order predicates,
    /// `zext` widening, `uitofp`. Reserved for a future unsigned scalar
    /// type; unreachable under the present type system.
    Unsigned,
}

impl ScalarSignedness {
    /// `true` for the signed witness — the boundary where codegen turns
    /// the stamp into the `signed` flag its `build_int_op` opcode table
    /// already consumes for the vector path.
    pub fn is_signed(self) -> bool {
        matches!(self, ScalarSignedness::Signed)
    }
}

/// Emission shape for a `Shared<T>` strong-count increment/decrement.
/// Stamped by sema's `hir_analyses::thread_locality` on
/// [`super::HirExprKind::RefcountInc`] / `RefcountDec` and on an
/// [`crate::ArrayElementCleanup::RefcountDec`] slot cleanup; codegen's
/// `alloc::refcount` emitters read the field instead of re-deriving the
/// class's thread-locality (CONV-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum RefcountAtomicity {
    /// Default — codegen emits `atomicrmw` (increment) / `atomicrmw` +
    /// last-drop `fence(Acquire)` (decrement). Correct for every class
    /// until `thread_locality` proves otherwise.
    #[default]
    Atomic,
    /// Sema proved this class's `Shared<T>` handle never crosses a
    /// `spawn` boundary — codegen emits a plain `load` + `add`/`sub` +
    /// `store`, and the decrement's last-drop edge skips the fence (no
    /// other thread can ever observe or race the count).
    Plain,
}

impl RefcountAtomicity {
    /// `true` for the [`Self::Plain`] (non-atomic) witness.
    pub fn is_plain(self) -> bool {
        matches!(self, RefcountAtomicity::Plain)
    }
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

    // The scalar-signedness stamp defaults to `Signed`: an unstamped op
    // node must fall to the conservative, currently-universal witness so
    // codegen keeps emitting `sdiv` / `S*` / `sext` / `sitofp`. A flipped
    // default would silently emit unsigned instructions for every scalar.
    #[test]
    fn test_scalar_signedness_defaults_to_signed() {
        assert_eq!(ScalarSignedness::default(), ScalarSignedness::Signed);
        assert!(ScalarSignedness::default().is_signed());
    }

    #[test]
    fn test_scalar_signedness_unsigned_is_not_signed() {
        assert!(!ScalarSignedness::Unsigned.is_signed());
        assert_ne!(ScalarSignedness::Signed, ScalarSignedness::Unsigned);
    }

    // The refcount-atomicity stamp defaults to `Atomic`: an unstamped
    // `RefcountInc`/`RefcountDec` node must fall to the conservative,
    // always-correct witness so codegen keeps emitting `atomicrmw` + the
    // last-drop fence. A flipped default would silently drop the ordering
    // guarantee for every class until `thread_locality` proves it safe.
    #[test]
    fn test_refcount_atomicity_defaults_to_atomic() {
        assert_eq!(RefcountAtomicity::default(), RefcountAtomicity::Atomic);
        assert!(!RefcountAtomicity::default().is_plain());
    }

    #[test]
    fn test_refcount_atomicity_plain_is_plain() {
        assert!(RefcountAtomicity::Plain.is_plain());
        assert_ne!(RefcountAtomicity::Atomic, RefcountAtomicity::Plain);
    }
}
