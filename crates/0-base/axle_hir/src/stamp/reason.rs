//! [`Reason`] — the rule a fact was proved under, and the one transformation
//! group that destroys it.

use serde::{Deserialize, Serialize};

use super::Invalidates;

/// The rule that produced a fact.
///
/// Grouped by fact family. A family gains variants as its analysis gains rules;
/// the enum stays flat so a dump line is one token and a reader never has to
/// know which family a reason belongs to in order to read it.
///
/// Every variant belongs to exactly one [`Invalidates`] group, named by
/// [`Self::invalidation_group`]. That mapping is what makes invalidation
/// selective rather than total, so adding a reason without deciding its group is
/// not possible: the match is exhaustive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Reason {
    /// Nothing was proven; the value is the safe default. The only reason that
    /// is never interesting, and the reason most facts carry.
    #[default]
    Conservative,

    // ── bounds: why a check was elided ────────────────────────────────────
    /// The index range and the length are both literal, and the range fits.
    StaticRangeBelowLength,
    /// A `for (i of 0..arr.length)` or an `i < arr.length` guard, plus a proven
    /// non-negative index.
    SymbolicLengthGuard,
    /// The relational engine discharged both halves of `0 <= i < bound` —
    /// the upper from a difference relation, the lower from a κ0 edge.
    RelationalUpperAndLower,
    /// The bound arrived as an entry fact every call site guarantees.
    CallerEntryFact,
    /// A loop invariant assumed at the header and verified on the back edge.
    LoopInvariantVerified,
    /// A class invariant (`keys.length == cap`, `mask == cap - 1`) consumed by
    /// a field-rooted access inside the class's own methods.
    ClassInvariant,
    /// A guard dominating this access already proved the same obligation.
    DominatingGuard,
    /// A preheader precheck replaced the per-iteration guard.
    HoistedPrecheck,
    /// Unchecked by the intrinsic's contract, not by proof — a multi-lane
    /// vector access, where a single-element bounds check is the wrong
    /// question. Distinguished from every reason above precisely because it
    /// proves nothing.
    IntrinsicUnchecked,

    // ── length source: where an element count came from ───────────────────
    /// The receiver type still said `T[N]` at lowering.
    ReceiverTypeStaticArray,
    /// The receiver type said `T[]` — the count lives in the header.
    ReceiverTypeDynamicArray,
    /// The declaring initialiser had a constant count and the binding is
    /// single-assignment.
    DeclaringInitConstCount,
    /// The binding is re-bound, so the declaring count describes a buffer it no
    /// longer holds; only the header describes the one being indexed.
    ReboundBufferHeader,

    // ── value ranges: what an interval proof established ───────────────────
    /// The value's interval is bounded below by zero, so a count derived from it
    /// cannot underflow the unsigned size product it feeds.
    ProvenNonNegativeCount,
    /// The divisor's interval is bounded below by one, so neither the zero-guard
    /// nor the `INT_MIN / -1` guard can fire.
    ProvenPositiveDivisorRange,
    /// The divisor is neither assigned nor address-taken inside any enclosing
    /// loop, so its reciprocal may be computed once in the preheader.
    DivisorLoopInvariant,
    /// The proven interval is inert at this site: nothing it reaches compares,
    /// branches on, or indexes with the value, so announcing it to the optimiser
    /// would cost instructions and buy nothing.
    ProvenBoundIsInert,

    // ── ownership and threading: what a release may assume ────────────────
    /// The class's shared handle never crosses a `spawn`, so no other thread can
    /// observe or race its strong count.
    ProvenThreadConfined,
    /// The callee neither retains the reference it is handed nor outlives the
    /// caller's own hold on it, so the caller's count covers the call.
    NonRetainingAndCallerDominated,
    /// Every return path of the function yields an allocation made on that path,
    /// so the returned pointer aliases nothing the caller already holds.
    EveryReturnPathFreshAlloc,
    /// The element type carries a per-slot teardown, so an unwritten slot has to
    /// read as null for the teardown walk to skip it.
    ElementNeedsTeardown,
    /// The buffer carries the `[capacity | length]` prefix, so its allocation
    /// base sits before the element base.
    HeaderedBuffer,
    /// The buffer came from the huge tier, whose release needs the exact byte
    /// size the mapping was created with.
    HugeTierExactSize,

    // ── parameter attributes: what a reference parameter may claim ─────────
    /// No write reaches the callee's memory through this parameter, and no copy
    /// of the pointer outlives the call.
    NoWriteThroughAndNoEscape,
    /// No copy of the pointer outlives the call, so nothing can observe the
    /// pointee afterwards through it.
    ProvenNonEscaping,
    /// Every access through this parameter is a write, and no read observes what
    /// was there before.
    WriteOnlyNoRead,

    // ── narrowing width: why a truncation keeps its operand's value ────────
    /// The operand's proven interval lies wholly inside the target type's value
    /// window — a **value** premise, and the only one an interval domain can
    /// supply.
    OperandIntervalFitsTarget,
    /// The value is bounded by a container's length, and that length is itself
    /// bounded by the declared width of the accessor that returns it — a
    /// **width** premise, which holds for values an interval domain sends to ⊤
    /// because they came out of memory.
    ContainerWidthBound,
    /// Every self-call sits in tail position and every parameter can live in a
    /// shadow local, so the recursion is a loop.
    EveryTailCallRewritable,
    /// The parameter is its function's only pointer and provably owns what it
    /// reaches, so nothing else names that memory.
    LonePointerUniqueOwner,
    /// The container declared the five upsert roles, and the two methods that
    /// run with a slot in hand are proven to leave it addressing what it
    /// addressed.
    RolesDeclaredAndProven,

    /// A gather: the address is unpredictable, and the index it comes from is
    /// read at a position the loop's own variable determines. The first half is
    /// what makes the load worth anticipating; the second is what makes
    /// anticipating it possible.
    ScatteredReadWithAffineIndex,

    /// The allocation is typed as the `Shared<T[]>` handle that holds it, so its
    /// block comes from the shared tier, whose count releases it.
    SharedHandleHoldsTheArray,
}

impl Reason {
    /// The one transformation group that destroys this rule.
    ///
    /// A rule is destroyed by exactly one kind of change, which is what makes
    /// invalidation cheap enough to be used: a pass that renumbers nodes should
    /// not have to discard a fact derived from a type. The mapping is a total
    /// match, so a new reason cannot be added without answering the question.
    pub fn invalidation_group(self) -> Invalidates {
        match self {
            // No proof to lose: the conservative default, and a contract that
            // rests on a signature rather than on the program's shape.
            Reason::Conservative | Reason::IntrinsicUnchecked => Invalidates::Nothing,

            // A rewrite of the body's control flow is what unmakes a tail-call
            // verdict; a re-layout is what unmakes the pointer one; and a slot
            // fusion rests on the bodies of the methods it calls.
            Reason::EveryTailCallRewritable => Invalidates::ControlFlow,
            Reason::LonePointerUniqueOwner => Invalidates::Layout,
            Reason::RolesDeclaredAndProven => Invalidates::ControlFlow,
            // The gather verdict is about a loop: its induction variable, its
            // body's shape, and which of the two indices walks in step. Move
            // the control flow and none of those questions has the same answer.
            Reason::ScatteredReadWithAffineIndex => Invalidates::ControlFlow,

            // Rest on where a guard, a precheck or a loop edge sits, or on a
            // dataflow fixpoint over the body — restructuring control flow moves
            // the proof out from under the fact.
            Reason::SymbolicLengthGuard
            | Reason::RelationalUpperAndLower
            | Reason::LoopInvariantVerified
            | Reason::DominatingGuard
            | Reason::HoistedPrecheck
            | Reason::ProvenNonNegativeCount
            | Reason::ProvenPositiveDivisorRange
            | Reason::DivisorLoopInvariant
            | Reason::ProvenBoundIsInert
            | Reason::OperandIntervalFitsTarget
            | Reason::ContainerWidthBound
            | Reason::EveryReturnPathFreshAlloc
            | Reason::NoWriteThroughAndNoEscape
            | Reason::ProvenNonEscaping
            | Reason::WriteOnlyNoRead => Invalidates::ControlFlow,

            // Rest on which buffer or value a binding currently holds; rebinding
            // it describes a different one.
            Reason::StaticRangeBelowLength
            | Reason::ReceiverTypeStaticArray
            | Reason::ReceiverTypeDynamicArray
            | Reason::DeclaringInitConstCount
            | Reason::ReboundBufferHeader
            | Reason::HeaderedBuffer
            | Reason::HugeTierExactSize
            | Reason::SharedHandleHoldsTheArray => Invalidates::BindingIdentity,

            // Rest on the set of call sites reaching a function, which cloning,
            // splicing and monomorphisation all change.
            Reason::CallerEntryFact
            | Reason::ProvenThreadConfined
            | Reason::NonRetainingAndCallerDominated => Invalidates::NodeNumbering,

            // Rest on a class's fields or their offsets.
            Reason::ClassInvariant | Reason::ElementNeedsTeardown => Invalidates::Layout,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conservative_belongs_to_no_invalidation_group() {
        // A fact with no proof has nothing to lose; putting it in a real group
        // would make every invalidation churn every default in the program.
        assert_eq!(
            Reason::Conservative.invalidation_group(),
            Invalidates::Nothing
        );
    }

    #[test]
    fn test_a_guard_derived_reason_is_destroyed_by_control_flow() {
        // The miscompile this exists to stop: an access hoisted out of the loop
        // that guarded it, carrying its elided check along.
        assert_eq!(
            Reason::DominatingGuard.invalidation_group(),
            Invalidates::ControlFlow
        );
        assert_eq!(
            Reason::HoistedPrecheck.invalidation_group(),
            Invalidates::ControlFlow
        );
    }

    #[test]
    fn test_a_binding_derived_reason_is_destroyed_by_rebinding() {
        assert_eq!(
            Reason::DeclaringInitConstCount.invalidation_group(),
            Invalidates::BindingIdentity
        );
        assert_eq!(
            Reason::HeaderedBuffer.invalidation_group(),
            Invalidates::BindingIdentity
        );
    }

    #[test]
    fn test_an_interprocedural_reason_is_destroyed_by_renumbering() {
        assert_eq!(
            Reason::CallerEntryFact.invalidation_group(),
            Invalidates::NodeNumbering
        );
    }

    #[test]
    fn test_a_layout_derived_reason_is_destroyed_by_a_layout_change() {
        assert_eq!(
            Reason::ClassInvariant.invalidation_group(),
            Invalidates::Layout
        );
    }
}
