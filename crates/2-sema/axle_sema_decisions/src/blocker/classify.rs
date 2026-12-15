//! Which refusals point at something a reader can make true.
//!
//! Entry: a [`Blocker`]. Exit: a yes or no derived from the blocker's own
//! repair line, so the classification and the text a reader is shown cannot
//! disagree and no second list of dead ends exists to drift.

use super::Blocker;

/// How a repair line opens when the refusal has nothing to supply: a choice the
/// pass made, a site that was never examined, or a design limit.
const NO_ACTION_OPENING: &str = "nothing";

impl Blocker {
    /// Whether a reader can act on this refusal, or it is a dead end.
    pub fn repair_class(self) -> RepairClass {
        match self {
            Blocker::ObligationNeverPosed
            | Blocker::CastOutsideBoundedIndexSlot
            | Blocker::CallGraphNotBuilt
            | Blocker::BodyNotAnalysable
            | Blocker::SplitOutOfItsCaller
            | Blocker::HandleClassHasNoStorage
            | Blocker::NothingToDo
            | Blocker::ProvenButNothingWouldUseIt
            | Blocker::SiblingPointerParameter
            | Blocker::AccessAlreadyWalksInStep
            | Blocker::TripCountBelowVectorFloor
            | Blocker::LocalIdSpaceExhausted
            | Blocker::StructFitsInArgumentRegisters
            | Blocker::ReleaseCarriesElementCleanup
            | Blocker::NativeNotWhitelisted
            | Blocker::BothArmsLeaveColdly
            | Blocker::BranchOutsideAnyLoop
            | Blocker::DynamicArrayLengthHeaderIsRead
            | Blocker::ParameterTypeHasNoCaptureGuarantee
            | Blocker::LoadReadsTheRawSlot
            | Blocker::CalledThroughOtherLowerers => RepairClass::DeadEnd,
            Blocker::NoUpperRelation
            | Blocker::IndexNotProvenNonNegative
            | Blocker::NoConvergence
            | Blocker::NoRecognisedLengthAccessor
            | Blocker::CallBarrierForgetsTerm
            | Blocker::DominatingIndexVariableDiffers
            | Blocker::DominatingOffsetTooNarrow
            | Blocker::IndexOffsetNegative
            | Blocker::DominatingGuardWasElided
            | Blocker::DominatingGuardOnAnotherArray
            | Blocker::ControlFlowNotModelled
            | Blocker::CoalesceOperandNotACall
            | Blocker::CalleeIsNotABoundedRead
            | Blocker::AccessorCallHasNoReceiver
            | Blocker::AccessorGuardNotTheExpectedShape
            | Blocker::DivisorNotLiteral
            | Blocker::DivisorNotProvenPositive
            | Blocker::DivisorNotLoopInvariant
            | Blocker::TripCountUnknown
            | Blocker::LoopContainsCall
            | Blocker::BoundNotLoopInvariant
            | Blocker::OperandIntervalTooWide
            | Blocker::CandidateOverBudget
            | Blocker::OpenWorld
            | Blocker::CalleeEscapesEnumeration
            | Blocker::CalleeIsExported
            | Blocker::CallerNotRecorded
            | Blocker::BodyTooLarge
            | Blocker::DeclaredCold
            | Blocker::DeclaredNeverInline
            | Blocker::CalleeIsNotAFactory
            | Blocker::ArgumentNotDuplicable
            | Blocker::EscapesFrame
            | Blocker::SizeNotStatic
            | Blocker::TeardownHasNoDestructor
            | Blocker::RecursionNotInTailPosition
            | Blocker::ParameterOwnsItsArgument
            | Blocker::NotEveryPathReturns
            | Blocker::AliasablePointee
            | Blocker::SignatureSharedWithIndirectCallers
            | Blocker::FunctionCallsItself
            | Blocker::ParameterWrittenInBody
            | Blocker::ParameterAddressTaken
            | Blocker::ParameterCapturedByClosure
            | Blocker::RoleSetIncomplete
            | Blocker::SlotWriteMayMoveStorage
            | Blocker::MethodShapeNotCallable
            | Blocker::PairShapeNotRecognised
            | Blocker::LoopNamesNoInduction
            | Blocker::NoIndexedReadOverALocalArray
            | Blocker::IndexIsNotAnArrayRead
            | Blocker::IndexArrayNotReadInStep
            | Blocker::IndexWalkNotRematerialisable
            | Blocker::ElementTypeNotScalar
            | Blocker::IndexElementNotInteger
            | Blocker::BufferLengthNotEstablished
            | Blocker::ReceiverDeclaredInsideTheLoop
            | Blocker::PassGatedOut
            | Blocker::InnerLoopNotProvenSmall
            | Blocker::StridedScatterAccess
            | Blocker::LoopShapeNotVectorisable
            | Blocker::MaskReadAsValue
            | Blocker::ClauseReadsPlaceNothingElseReads
            | Blocker::FlagNotATest
            | Blocker::LoopStartNotANonNegativeLiteral
            | Blocker::ClassHasNoConstructor
            | Blocker::ConstructorLeavesAFieldUnwritten
            | Blocker::StoreNotProvenUnique
            | Blocker::ClassLayoutIsFrozen
            | Blocker::TraitObjectHasNoCountedRelease
            | Blocker::ParameterRetainsReference
            | Blocker::ArgumentNotStable
            | Blocker::NoObservedCallSite
            | Blocker::AliasReadMoreThanOnce
            | Blocker::AliasNotReadAsProjectionReceiver
            | Blocker::AliasRepointed
            | Blocker::AliasSourceRepointed
            | Blocker::AliasSourceReadByConsumer
            | Blocker::WideWorkBelowTheCallCost
            | Blocker::BodyCannotBeCopied
            | Blocker::WideCalleeCannotBeCopied
            | Blocker::NoCopiedCallerEntersIt
            | Blocker::HotLoopCannotLeave
            | Blocker::OperandTypesDiffer
            | Blocker::DivisorNotMersenne
            | Blocker::DivisorShiftOutsideWidth
            | Blocker::DividendRangeNotProven
            | Blocker::DividendOutsideExactWindow
            | Blocker::DividendNotCheapToRepeat
            | Blocker::NoRecognisedGrowShape
            | Blocker::AllocationTierCannotRealloc
            | Blocker::CopyNotALeadingPrefix
            | Blocker::CopyCounterNotProvenZero
            | Blocker::ReplacementAllocationNotAdjacent
            | Blocker::CheckedCountMovesBeforeTheAllocation
            | Blocker::OldBufferStillNamed
            | Blocker::CountRangeNotProven
            | Blocker::CountMayBeNegative
            | Blocker::CountNotBoundedAbove
            | Blocker::BodyHoldsLoop
            | Blocker::BodyMayUnwind
            | Blocker::BodyReleasesStorage
            | Blocker::BodySynchronizes
            | Blocker::BodyHoldsOpaqueStatement
            | Blocker::BodyWritesMemory
            | Blocker::CalleeHasNoSummary
            | Blocker::ExpressionNotEffectFree
            | Blocker::PatternReadsMemory
            | Blocker::BodyResetsArena
            | Blocker::BodyRunsOpaqueCode
            | Blocker::CalleeTargetUnresolved
            | Blocker::CalleeMayFree
            | Blocker::SomePathLeavesNormally
            | Blocker::ArgumentNotByValueScalar
            | Blocker::QuotientTruncatedToIndex
            | Blocker::ConditionNotTwoLoadedValues
            | Blocker::ConditionFedByItsOwnResult
            | Blocker::ParameterPassedMutable
            | Blocker::ParameterReadInBody
            | Blocker::LoadedPointerMayBeNull
            | Blocker::BindingNullabilityNotProven
            | Blocker::CalledFromOutsideTheProgram
            | Blocker::FunctionAddressTaken
            | Blocker::ArenaValueOutlivesIteration => RepairClass::Premise,
        }
    }

    /// Whether a reader can act on this refusal: it names a premise to supply,
    /// rather than a choice, a dead end or a gap in what the pass examined.
    ///
    /// Conservative toward the reader: an answer is a premise unless the repair
    /// line says outright that there is nothing to do, so a new variant is
    /// listed as actionable until its text says otherwise.
    pub fn points_at_a_premise(self) -> bool {
        !self.what_would_unblock().starts_with(NO_ACTION_OPENING)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Refusals whose repair line opens with `nothing`: a premise would be
    /// invented for them.
    const DEAD_ENDS: [Blocker; 14] = [
        Blocker::ObligationNeverPosed,
        Blocker::CastOutsideBoundedIndexSlot,
        Blocker::BodyNotAnalysable,
        Blocker::SplitOutOfItsCaller,
        Blocker::HandleClassHasNoStorage,
        Blocker::NothingToDo,
        Blocker::ProvenButNothingWouldUseIt,
        Blocker::SiblingPointerParameter,
        Blocker::AccessAlreadyWalksInStep,
        Blocker::TripCountBelowVectorFloor,
        Blocker::LocalIdSpaceExhausted,
        Blocker::NativeNotWhitelisted,
        Blocker::BothArmsLeaveColdly,
        Blocker::LoadReadsTheRawSlot,
    ];

    /// Refusals that name a premise a reader can supply.
    const ACTIONABLE: [Blocker; 8] = [
        Blocker::NoUpperRelation,
        Blocker::IndexNotProvenNonNegative,
        Blocker::DivisorNotProvenPositive,
        Blocker::DivisorNotLoopInvariant,
        Blocker::TripCountUnknown,
        Blocker::LoopContainsCall,
        Blocker::BindingNullabilityNotProven,
        Blocker::PassGatedOut,
    ];

    #[test]
    fn test_points_at_a_premise_dead_ends_do_not() {
        for blocker in DEAD_ENDS {
            assert!(!blocker.points_at_a_premise(), "{blocker:?}");
        }
    }

    #[test]
    fn test_points_at_a_premise_a_supplied_premise_does() {
        for blocker in ACTIONABLE {
            assert!(blocker.points_at_a_premise(), "{blocker:?}");
        }
    }
}
