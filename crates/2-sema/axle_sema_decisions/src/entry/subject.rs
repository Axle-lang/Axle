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
    /// Who releases a value: what a name holds where its type does not settle
    /// it (a choice among several objects, a loan on some paths, a function
    /// value and its environment), and every allocation, field or name the
    /// release walk leaves unreleased.
    NameRelease,
    /// What a function lets its callers conclude about the inputs they hand it:
    /// whether its result may name one, whether a constructor keeps the object
    /// it builds. Every release a caller owes around the call rests on it.
    InputFlow,
    /// What a finished body releases, read back after the last pass that
    /// rewrites one: a value nobody gives back, or one given back twice.
    FinalRelease,
    /// What a call to a function may write of its caller's memory.
    CalleeWrites,
    /// Did this pass change anything a later stage reads.
    ///
    /// Filed for every scheduled pass by the schedule-level observer, whether
    /// or not anyone instrumented it. Consumers separate the two tiers on this
    /// variant, so it is the one that most needs not to be a literal.
    PassEffect,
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
    /// Whether a frame that waits can be a state machine, or keeps a stack.
    FrameForm,
    /// Whether a function a `spawn` runs is copied into a state machine, or
    /// runs its own body on a stack.
    MachineClone,
    /// Whether a machine runs on the stack of the carrier that resumes it, or
    /// needs a task with one of its own.
    LaunchBacking,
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
            Subject::NameRelease => "name release",
            Subject::InputFlow => "input flow",
            Subject::FinalRelease => "final release",
            Subject::CalleeWrites => "callee writes",
            Subject::PassEffect => "pass effect",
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
            Subject::FrameForm => "frame form",
            Subject::MachineClone => "machine clone",
            Subject::LaunchBacking => "launch backing",
        }
    }

    /// Every subject, for a caller listing what can be asked about.
    pub const ALL: [Subject; 39] = [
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
        Subject::NameRelease,
        Subject::InputFlow,
        Subject::FinalRelease,
        Subject::CalleeWrites,
        Subject::PassEffect,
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
        Subject::FrameForm,
        Subject::MachineClone,
        Subject::LaunchBacking,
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

    /// The subject declared right after this one, `None` for the last.
    ///
    /// An exhaustive match with no wildcard: a variant added to the enum breaks
    /// this build until it takes its place in the chain, which is what lets the
    /// test below ask the enum for its own arity.
    fn declared_after(subject: Subject) -> Option<Subject> {
        match subject {
            Subject::BoundsCheck => Some(Subject::DivGuard),
            Subject::DivGuard => Some(Subject::AllocationTier),
            Subject::AllocationTier => Some(Subject::ClosureEnvironment),
            Subject::ClosureEnvironment => Some(Subject::Assume),
            Subject::Assume => Some(Subject::NarrowingWidth),
            Subject::NarrowingWidth => Some(Subject::TripCount),
            Subject::TripCount => Some(Subject::Inline),
            Subject::Inline => Some(Subject::Vectorisation),
            Subject::Vectorisation => Some(Subject::RefcountAtomicity),
            Subject::RefcountAtomicity => Some(Subject::ZeroInit),
            Subject::ZeroInit => Some(Subject::ParameterAbi),
            Subject::ParameterAbi => Some(Subject::TailCall),
            Subject::TailCall => Some(Subject::FaultDisposition),
            Subject::FaultDisposition => Some(Subject::SlotFusion),
            Subject::SlotFusion => Some(Subject::Prefetch),
            Subject::Prefetch => Some(Subject::ObjectSharing),
            Subject::ObjectSharing => Some(Subject::ParameterRefcountConvention),
            Subject::ParameterRefcountConvention => Some(Subject::AliasRefcountPair),
            Subject::AliasRefcountPair => Some(Subject::NameRelease),
            Subject::NameRelease => Some(Subject::InputFlow),
            Subject::InputFlow => Some(Subject::FinalRelease),
            Subject::FinalRelease => Some(Subject::CalleeWrites),
            Subject::CalleeWrites => Some(Subject::PassEffect),
            Subject::PassEffect => Some(Subject::RemainderFold),
            Subject::RemainderFold => Some(Subject::ReallocFusion),
            Subject::ReallocFusion => Some(Subject::ArrayCountGuard),
            Subject::ArrayCountGuard => Some(Subject::MemoryEffect),
            Subject::MemoryEffect => Some(Subject::NoFree),
            Subject::NoFree => Some(Subject::ColdFunction),
            Subject::ColdFunction => Some(Subject::ColdBranchArm),
            Subject::ColdBranchArm => Some(Subject::TailQualifier),
            Subject::TailQualifier => Some(Subject::BranchHint),
            Subject::BranchHint => Some(Subject::IterationRewind),
            Subject::IterationRewind => Some(Subject::LoadAssumption),
            Subject::LoadAssumption => Some(Subject::CallingConvention),
            Subject::CallingConvention => Some(Subject::FrameForm),
            Subject::FrameForm => Some(Subject::MachineClone),
            Subject::MachineClone => Some(Subject::LaunchBacking),
            Subject::LaunchBacking => None,
        }
    }

    /// `ALL` is what a caller lists the askable axes from, so a variant missing
    /// from it is a question nobody can discover. The chain of
    /// [`declared_after`] is the enum's own order, so `ALL` must equal it.
    #[test]
    fn test_all_equals_the_enums_own_declaration_chain() {
        let mut chain = vec![Subject::BoundsCheck];
        while let Some(next) = chain.last().copied().and_then(declared_after) {
            chain.push(next);
            assert!(
                chain.len() <= Subject::ALL.len(),
                "the chain outgrew `ALL` or cycles: {chain:?}"
            );
        }
        assert_eq!(Subject::ALL.to_vec(), chain);
    }

    /// Named subjects a query depends on stay askable.
    #[test]
    fn test_all_holds_the_subjects_queries_depend_on() {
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
