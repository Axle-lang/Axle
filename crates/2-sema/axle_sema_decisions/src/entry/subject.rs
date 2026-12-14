//! What a verdict is *about* — the axis, never the verdict itself.
//!
//! # Why a type and not a string
//!
//! The subject is the axis a reader queries on (`axle_why not:bounds`), and it
//! is compared in code to separate the schedule-wide tier from the per-site
//! one. Both of those break silently on a typo: a producer writing
//! `"bounds heck"` files a verdict no query will ever return and no reader will
//! ever miss, because the answer to "why is this check here" is *supposed* to
//! be able to come back empty.
//!
//! A closed enumeration cannot be misspelled, and it is small on purpose. The
//! subject names the *kind of question*, not the pass and not the outcome —
//! several passes decide bounds checks, and a reader asking about one wants all
//! of them.

/// The axis a decision was taken on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Subject {
    /// Whether an indexed access keeps its guard.
    BoundsCheck,
    /// Whether a division keeps its zero / `INT_MIN` guard.
    DivGuard,
    /// Which tier backs an allocation, and whether it can leave the heap.
    AllocationTier,
    /// Where a closure's captured environment lives.
    ClosureEnvironment,
    /// Whether a proven bound is announced to the backend.
    Assume,
    /// The width a narrowing cast commits to.
    NarrowingWidth,
    /// A loop's iteration count.
    TripCount,
    /// Whether a call is inlined.
    Inline,
    /// Whether a loop is vectorised.
    Vectorisation,
    /// Whether a class's refcount operations can drop the atomics.
    RefcountAtomicity,
    /// Whether a buffer's initialising store can be skipped.
    ZeroInit,
    /// The by-value / by-reference attributes a parameter carries to LLVM.
    ParameterAbi,
    /// Whether a self-recursive call becomes a loop.
    TailCall,
    /// Whether a call is treated as able to raise.
    FaultDisposition,
    /// Whether a container's lookup-then-update pair spends one probe.
    SlotFusion,
    /// Whether a scattered read is anticipated by a cache hint.
    Prefetch,
    /// Whether the instances of a class may be held by several owning places,
    /// and so must be counted.
    ObjectSharing,
    /// Whether a `Shared<T>` parameter is lent for the call, so the caller's
    /// inc/dec pair around the argument can be dropped.
    ParameterRefcountConvention,
    /// Whether a `Shared<T>` alias binding keeps its own inc/dec pair, or rides
    /// on the count of the binding it was read from.
    AliasRefcountPair,
    /// What a call to a function may write of its caller's memory.
    CalleeWrites,
    /// Did this pass change anything a later stage reads.
    ///
    /// Filed for every scheduled pass by the schedule-level observer, whether
    /// or not anyone instrumented it. Consumers separate the two tiers on this
    /// variant, so it is the one that most needs not to be a literal.
    PassEffect,
    /// Whether a function gets a copy compiled for a wider CPU level, entered
    /// by a switch on the host's level.
    CpuLevelCopy,
    /// Whether a hot loop leaves its function for a function of its own, so
    /// that it alone is entered by a switch on the host's level.
    HotLoopMove,
    /// Whether a remainder by `2^k - 1` is computed by a fold and one subtract
    /// instead of a division.
    RemainderFold,
    /// Whether a hand-written grow of a buffer — allocate, copy the live
    /// prefix, release the old block — becomes one `realloc`.
    ReallocFusion,
    /// Whether a counted allocation keeps its `count < 0` guard, and whether a
    /// finite ceiling on the count discharges its size-overflow trap.
    ArrayCountGuard,
    /// Which `memory(...)` effect a function's body is proven to have, and so
    /// what a caller may merge, reorder or hoist across a call to it.
    MemoryEffect,
    /// Whether a function frees nothing a caller can observe, so a caller may
    /// keep a load across a call to it.
    NoFree,
    /// Whether a function is laid out on the unlikely side: declared
    /// `@heat(cold)`, or leaving by `throw` on every path.
    ColdFunction,
    /// Whether one arm of an `if` is weighted as the unlikely side.
    ColdBranchArm,
    /// Whether a call that is returned carries LLVM's `tail` qualifier.
    TailQualifier,
    /// Whether an `if` whose choice follows loaded data is tagged so the
    /// optimiser keeps it a conditional move.
    BranchHint,
    /// Whether a loop rewinds its arena to the mark taken at the start of each
    /// iteration.
    IterationRewind,
    /// Whether the load of a pointer carries the `!nonnull` and
    /// `!dereferenceable` assumptions.
    LoadAssumption,
    /// Whether a function takes the private calling convention or keeps the C
    /// one.
    CallingConvention,
}

impl Subject {
    /// The spelling a query matches and a report prints.
    pub fn label(self) -> &'static str {
        match self {
            Subject::BoundsCheck => "bounds check",
            Subject::DivGuard => "div guard",
            Subject::AllocationTier => "allocation tier",
            Subject::ClosureEnvironment => "closure environment",
            Subject::Assume => "assume",
            Subject::NarrowingWidth => "narrowing width",
            Subject::TripCount => "trip count",
            Subject::Inline => "inline",
            Subject::Vectorisation => "vectorisation",
            Subject::RefcountAtomicity => "refcount atomicity",
            Subject::ZeroInit => "zero init",
            Subject::ParameterAbi => "parameter abi",
            Subject::TailCall => "tail call",
            Subject::FaultDisposition => "fault disposition",
            Subject::SlotFusion => "slot fusion",
            Subject::Prefetch => "prefetch",
            Subject::ObjectSharing => "object sharing",
            Subject::ParameterRefcountConvention => "parameter refcount convention",
            Subject::AliasRefcountPair => "alias refcount pair",
            Subject::CalleeWrites => "callee writes",
            Subject::PassEffect => "pass effect",
            Subject::CpuLevelCopy => "cpu level copy",
            Subject::HotLoopMove => "hot loop move",
            Subject::RemainderFold => "remainder fold",
            Subject::ReallocFusion => "realloc fusion",
            Subject::ArrayCountGuard => "array count guard",
            Subject::MemoryEffect => "memory effect",
            Subject::NoFree => "no free",
            Subject::ColdFunction => "cold function",
            Subject::ColdBranchArm => "cold branch arm",
            Subject::TailQualifier => "tail qualifier",
            Subject::BranchHint => "branch hint",
            Subject::IterationRewind => "iteration rewind",
            Subject::LoadAssumption => "load assumption",
            Subject::CallingConvention => "calling convention",
        }
    }

    /// Every subject, for a caller listing what can be asked about.
    pub const ALL: [Subject; 35] = [
        Subject::BoundsCheck,
        Subject::DivGuard,
        Subject::AllocationTier,
        Subject::ClosureEnvironment,
        Subject::Assume,
        Subject::NarrowingWidth,
        Subject::TripCount,
        Subject::Inline,
        Subject::Vectorisation,
        Subject::RefcountAtomicity,
        Subject::ZeroInit,
        Subject::ParameterAbi,
        Subject::TailCall,
        Subject::FaultDisposition,
        Subject::SlotFusion,
        Subject::Prefetch,
        Subject::ObjectSharing,
        Subject::ParameterRefcountConvention,
        Subject::AliasRefcountPair,
        Subject::CalleeWrites,
        Subject::PassEffect,
        Subject::CpuLevelCopy,
        Subject::HotLoopMove,
        Subject::RemainderFold,
        Subject::ReallocFusion,
        Subject::ArrayCountGuard,
        Subject::MemoryEffect,
        Subject::NoFree,
        Subject::ColdFunction,
        Subject::ColdBranchArm,
        Subject::TailQualifier,
        Subject::BranchHint,
        Subject::IterationRewind,
        Subject::LoadAssumption,
        Subject::CallingConvention,
    ];
}

#[cfg(test)]
mod tests {
    use crate::Subject;

    /// Two subjects sharing a spelling would silently merge in every report,
    /// and a query for one would return the other's verdicts.
    #[test]
    fn test_every_subject_label_is_distinct() {
        let mut seen: Vec<&str> = Subject::ALL.iter().map(|s| s.label()).collect();
        seen.sort_unstable();
        let count = seen.len();
        seen.dedup();
        assert_eq!(count, seen.len(), "two subjects share a label: {seen:?}");
    }

    /// `ALL` is what a caller lists the askable axes from, so a variant missing
    /// from it is a question nobody can discover.
    #[test]
    fn test_all_holds_every_variant() {
        assert_eq!(Subject::ALL.len(), 35);
        assert!(Subject::ALL.contains(&Subject::HotLoopMove));
        assert!(Subject::ALL.contains(&Subject::RemainderFold));
        assert!(Subject::ALL.contains(&Subject::ReallocFusion));
        assert!(Subject::ALL.contains(&Subject::ArrayCountGuard));
        assert!(Subject::ALL.contains(&Subject::MemoryEffect));
        assert!(Subject::ALL.contains(&Subject::NoFree));
        assert!(Subject::ALL.contains(&Subject::ColdFunction));
        assert!(Subject::ALL.contains(&Subject::ColdBranchArm));
        assert!(Subject::ALL.contains(&Subject::TailQualifier));
        assert!(Subject::ALL.contains(&Subject::BranchHint));
        assert!(Subject::ALL.contains(&Subject::IterationRewind));
        assert!(Subject::ALL.contains(&Subject::LoadAssumption));
        assert!(Subject::ALL.contains(&Subject::CallingConvention));
        assert!(Subject::ALL.contains(&Subject::PassEffect));
    }
}
