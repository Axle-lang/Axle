//! Signedness witnesses stamped on index / range expressions by
//! sema, read by codegen to pick between `zext` / `sext` widenings
//! and unsigned / signed integer comparisons.

use std::collections::HashSet;

use crate::{PassId, Reason, Stamped, TypeId};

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
/// [`crate::ArrayCountCheck`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum BoundsCheckPolicy {
    /// Conservative default — codegen emits `icmp uge idx, N → trap`
    /// against a statically-known length `N`. A missed elision only
    /// adds a redundant check, never UB.
    #[default]
    Checked,
    /// **Sema proved** `0 ≤ idx < N` against the live range scope — codegen
    /// emits the bare GEP, no guard.
    ///
    /// Distinct from [`Self::Waived`], and the distinction is the point: both
    /// mean "emit no guard", and they mean opposite things about *why*. A
    /// proof is the compiler's, so an access standing behind it may be reasoned
    /// from — a dominator set may be seeded from it, and `inbounds` may be
    /// claimed on the strength of it. A waiver is the author's, and the
    /// compiler knows nothing. Collapsing the two left codegen's own reason
    /// string ("sema proved the bound") false on every `unsafe` access, and
    /// left the elision passes unable to state which one they were declining.
    Elided,
    /// The **author** signed for the bound under `unsafe` (`getUnchecked` /
    /// `setUnchecked`). Codegen emits no guard, exactly as for [`Self::Elided`],
    /// and nothing else may be inferred: the compiler proved nothing here, so
    /// no dominator set is seeded from it and no claim rests on it.
    Waived,
}

impl BoundsCheckPolicy {
    /// The policy that follows from `proven` being concluded about an access
    /// holding `self`.
    ///
    /// A proof removes a guard the compiler placed ([`Self::Checked`] becomes
    /// [`Self::Elided`]) and does nothing else. It does not reclassify the
    /// author's [`Self::Waived`] as a compiler proof, which would seed a
    /// dominator set from a bound nobody proved, and nothing here puts a
    /// removed guard back. [`Stamped::concluded`] is its one caller.
    #[must_use]
    pub fn after(self, proven: Self) -> Self {
        match (self, proven) {
            (Self::Checked, Self::Elided) => Self::Elided,
            (Self::Checked, Self::Checked)
            | (Self::Checked, Self::Waived)
            | (Self::Elided, Self::Checked)
            | (Self::Elided, Self::Elided)
            | (Self::Elided, Self::Waived)
            | (Self::Waived, Self::Checked)
            | (Self::Waived, Self::Elided)
            | (Self::Waived, Self::Waived) => self,
        }
    }
}

impl Stamped<BoundsCheckPolicy> {
    /// The stamp after `verdict` is concluded about the access holding `self`:
    /// replaced whole, provenance included, when the policy moves
    /// ([`BoundsCheckPolicy::after`]), kept when it does not.
    ///
    /// So the first proof that elides a guard is the one recorded: a second
    /// system proving the same access again changes nothing, and a dump names
    /// the system whose proof the elision rests on. The node doors
    /// (`HirIndexExpr::set_check`, `HirLValue::set_index_check`) are its
    /// callers.
    #[must_use]
    pub fn concluded(self, verdict: Self) -> Self {
        match self.value.after(verdict.value) == self.value {
            true => self,
            false => verdict,
        }
    }

    /// The stamp once the premise of the lowering-time length proof is gone:
    /// the guard comes back when the elision is that proof's, and every other
    /// stamp is kept.
    ///
    /// The one way a removed guard is put back, and narrow on purpose. Lowering
    /// proves `xs[i]` under `for (i of 0..xs.length)` on the premise that the
    /// header reads `xs.length` again on every turn, so `i` is below the length
    /// of the `xs` the access reads; only the pass that binds that end once
    /// knows when the premise stops holding. A proof by any other system rests
    /// on its own premises, and an author's waiver on none, so both stay.
    #[must_use]
    pub fn without_symbolic_length_proof(self) -> Self {
        let symbolic_length_proof = Stamped::new(
            BoundsCheckPolicy::Elided,
            PassId::Lowering,
            Reason::SymbolicLengthGuard,
        );
        match self == symbolic_length_proof {
            true => Stamped::conservative(BoundsCheckPolicy::Checked),
            false => self,
        }
    }
}

/// Where an indexed receiver's element count comes from.
///
/// Stamped by `bounds::check_index_access` at lowering — the last point the
/// answer is visible. The receiver's type says `Array { Static(n) }` /
/// `Array { Dynamic }` *there*, and afterwards it does not: the same buffer
/// reads as `HeapOwned(I32)`, with no `Array` marker, which is
/// indistinguishable from an owned object. So every later consumer that asked
/// the type was asking something the type had stopped answering — three of them
/// did, and one silently saw almost no array at all.
///
/// Read by codegen (`mem::index::array_len`) to pick the length it compares
/// against and the GEP source type it addresses through, and by the analyses
/// that need to know whether a length is even *readable* at a given program
/// point.
///
/// **Which way [`Unknown`](Self::Unknown) is conservative.** For an *analysis*
/// it is the safe default: a pass that cannot establish where a length lives
/// must not move, hoist or elide the check that reads it, and `Unknown` is what
/// makes it decline. For *codegen's guard* it is the opposite — an `Unknown`
/// access emits **no** bounds trap at all. That is correct only because
/// `Unknown` means precisely "no length exists for this receiver": the
/// receiver is a bare pointer (a scalar `HeapOwned<T>` indexed as a raw
/// pointer, an `unsafe` `getUnchecked`), so there is no header to load and no
/// count to compare against. A guard synthesised there would compare the index
/// against whatever bytes precede the buffer — a worse outcome than no guard.
///
/// The invariant that keeps the two readings compatible: **a receiver that does
/// carry a length never reaches codegen stamped `Unknown`.** A static `T[N]` is
/// [`Const`](Self::Const), a headered `T[]` / `new T[n]` buffer is
/// [`Header`](Self::Header) or [`Const`](Self::Const), and every synthesised
/// access to such a buffer stamps the source it knows. `Unknown` is a statement
/// about the receiver, not an admission of ignorance about it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum HirLenSource {
    /// No length exists for this receiver — a bare pointer with no header and
    /// no count. Codegen emits no guard (there is nothing to compare against)
    /// and addresses it with the flat `T [i]` GEP; an analysis treats it as
    /// "unprovable" and moves nothing.
    #[default]
    Unknown,
    /// A compile-time constant: a static `T[N]`.
    Const(u64),
    /// The `[capacity | length]` header the buffer carries at `ptr - 8`.
    Header,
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
/// `u8`…`u64` are ordinary scalar types, so the stamp decides a real
/// instruction at every integer node rather than resolving one way: a node
/// the stamping pass does not reach keeps the [`ScalarSignedness::Signed`]
/// default, and codegen sign-extends an unsigned value. Which is why the
/// pass is mandatory and not an optimisation — an un-stamped node yields
/// well-formed IR that computes something else. The fact is decided once,
/// in sema, and only read here (CONV-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ScalarSignedness {
    /// Signed integer op — `sdiv`/`srem`, the `S*` order predicates,
    /// `sext` widening, `sitofp`. The witness `i8`…`i64`, a signed `enum`
    /// backing, `Bool` and `Char` carry. It is the default because it is
    /// the answer for the operand shapes that carry no stamp at all, not
    /// because it is the answer for every operand.
    #[default]
    Signed,
    /// Unsigned integer op — `udiv`/`urem`, the `U*` order predicates,
    /// `zext` widening, `uitofp`. The witness `u8`…`u64` and an unsigned
    /// `enum` backing (`enum E as u8`) carry.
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
    /// The discipline of a count on an instance of `class`, given the classes
    /// proven never to reach another thread: `Plain` for one of them, `Atomic`
    /// for any other and for a referent whose class is not known.
    ///
    /// The one statement of the rule. The pass that proves the set stamps each
    /// refcount node through it, and a site with no node to carry the stamp
    /// asks it with the same set, so the two cannot answer differently for one
    /// class.
    pub fn of_class(class: Option<TypeId>, thread_confined: &HashSet<TypeId>) -> Self {
        match class {
            Some(id) if thread_confined.contains(&id) => RefcountAtomicity::Plain,
            Some(_) | None => RefcountAtomicity::Atomic,
        }
    }

    /// `true` for the [`Self::Plain`] (non-atomic) witness.
    pub fn is_plain(self) -> bool {
        matches!(self, RefcountAtomicity::Plain)
    }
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
    use crate::{PassId, Reason};

    // The defaults are safety-critical: an unstamped node must fall to
    // the *conservative* witness (sign-extend / emit-the-guard /
    // signed-compare). A flipped default silently produces wrong
    // widenings or drops a bounds check, so lock each one.

    /// A count is plain only for a class proven confined to one thread. An
    /// unknown class and a class outside the set both keep the atomic
    /// operation: a count wrongly plain races.
    #[test]
    fn test_refcount_atomicity_of_class_is_plain_only_for_a_confined_class() {
        let confined = TypeId::new(3);
        let shared = TypeId::new(4);
        let thread_confined = HashSet::from([confined]);

        assert_eq!(
            RefcountAtomicity::of_class(Some(confined), &thread_confined),
            RefcountAtomicity::Plain
        );
        assert_eq!(
            RefcountAtomicity::of_class(Some(shared), &thread_confined),
            RefcountAtomicity::Atomic
        );
        assert_eq!(
            RefcountAtomicity::of_class(None, &thread_confined),
            RefcountAtomicity::Atomic
        );
    }

    #[test]
    fn test_index_signedness_defaults_to_signed() {
        assert_eq!(IndexSignedness::default(), IndexSignedness::Signed);
    }

    #[test]
    fn test_bounds_check_policy_defaults_to_checked() {
        assert_eq!(BoundsCheckPolicy::default(), BoundsCheckPolicy::Checked);
    }

    // `HirLenSource` defaults to the side conservative for the analyses and
    // *permissive* for codegen's guard: `Unknown` emits no bounds trap. That holds
    // only while `Unknown` means "no length known", so the default stays `Unknown`
    // and must never become `Header`, which loads a header off a bare pointer.
    #[test]
    fn test_len_source_defaults_to_unknown() {
        assert_eq!(HirLenSource::default(), HirLenSource::Unknown);
    }

    #[test]
    fn test_len_source_witnesses_are_distinct() {
        assert_ne!(HirLenSource::Unknown, HirLenSource::Header);
        assert_ne!(HirLenSource::Const(0), HirLenSource::Unknown);
        assert_ne!(HirLenSource::Const(4), HirLenSource::Const(8));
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
    // `RefcountInc`/`RefcountDec` must keep codegen emitting `atomicrmw` + the
    // last-drop fence. A flipped default would drop the ordering guarantee for
    // every class until `thread_locality` proves it safe.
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

    /// A proof by `by` under `why`.
    fn elided_by(by: PassId, why: Reason) -> Stamped<BoundsCheckPolicy> {
        Stamped::new(BoundsCheckPolicy::Elided, by, why)
    }

    #[test]
    fn test_bounds_check_concluded_takes_the_verdict_on_a_compiler_guard() {
        let checked = Stamped::conservative(BoundsCheckPolicy::Checked);
        let verdict = elided_by(PassId::Range, Reason::StaticRangeBelowLength);
        assert_eq!(checked.concluded(verdict), verdict);
    }

    #[test]
    fn test_bounds_check_concluded_keeps_the_first_prover() {
        let first = elided_by(PassId::Range, Reason::StaticRangeBelowLength);
        let second = elided_by(PassId::Relational, Reason::RelationalUpperAndLower);
        assert_eq!(first.concluded(second), first);
    }

    #[test]
    fn test_bounds_check_concluded_leaves_an_authors_waiver_a_waiver() {
        let waived = Stamped::new(
            BoundsCheckPolicy::Waived,
            PassId::Lowering,
            Reason::AuthorWaived,
        );
        let verdict = elided_by(PassId::BoundsDom, Reason::DominatingGuard);
        assert_eq!(waived.concluded(verdict), waived);
    }

    /// Reddens when the withdrawal keeps the lowering-time length proof: the
    /// access would read past an array its loop rebinds.
    #[test]
    fn test_bounds_check_without_symbolic_length_proof_puts_its_guard_back() {
        let proof = elided_by(PassId::Lowering, Reason::SymbolicLengthGuard);
        assert_eq!(
            proof.without_symbolic_length_proof(),
            Stamped::conservative(BoundsCheckPolicy::Checked)
        );
    }

    /// Reddens when the withdrawal reaches past its own proof: a static range,
    /// another system's proof and an author's waiver rest on other premises.
    #[test]
    fn test_bounds_check_without_symbolic_length_proof_keeps_every_other_stamp() {
        let kept = [
            elided_by(PassId::Lowering, Reason::StaticRangeBelowLength),
            elided_by(PassId::Relational, Reason::RelationalUpperAndLower),
            Stamped::new(
                BoundsCheckPolicy::Waived,
                PassId::Lowering,
                Reason::AuthorWaived,
            ),
            Stamped::conservative(BoundsCheckPolicy::Checked),
        ];
        for stamp in kept {
            assert_eq!(stamp.without_symbolic_length_proof(), stamp);
        }
    }

    #[test]
    fn test_bounds_check_never_puts_a_removed_guard_back() {
        let elided = BoundsCheckPolicy::Elided;
        assert_eq!(
            elided.after(BoundsCheckPolicy::Checked),
            BoundsCheckPolicy::Elided
        );
    }
}
