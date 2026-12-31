//! Which refusals point at something a reader can make true.
//!
//! Entry: a [`Blocker`]. Exit: a [`RepairClass`] decided by an exhaustive
//! `match` over the enum, so a new variant must be classified to compile. The
//! repair line is prose and is not the source of truth; a test holds the two in
//! agreement, so rewording a line without reclassifying its blocker goes red.

use super::Blocker;

/// How a repair line opens when the refusal has nothing to supply: a choice the
/// pass made, a site that was never examined, or a design limit.
#[cfg(test)]
const NO_ACTION_OPENING: &str = "nothing";

/// What a reader can do about a refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairClass {
    /// A premise the reader can supply: a guard, a bound, a different shape.
    Premise,
    /// A choice the pass made, a site it never examined, or a design limit:
    /// inventing a premise for it would mislead.
    DeadEnd,
}

impl Blocker {
    /// Whether a reader can act on this refusal, or it is a dead end.
    pub fn repair_class(self) -> RepairClass {
        match self {
            Blocker::ObligationNeverPosed
            | Blocker::CastOutsideBoundedIndexSlot
            | Blocker::CallGraphNotBuilt
            | Blocker::ReleasedTwice
            | Blocker::BodyNotAnalysable
            | Blocker::SplitOutOfItsCaller
            | Blocker::HandleClassHasNoStorage
            | Blocker::ElementsOwnResources
            | Blocker::BufferGrownByRealloc
            | Blocker::BufferStoredInDynamicSlot
            | Blocker::NoBodyToCopy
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
            | Blocker::CalledThroughOtherLowerers
            | Blocker::ConstructorUnread
            | Blocker::NoEscapeVerdict
            | Blocker::NativeOwnsStorage
            | Blocker::NoSingleReleaser
            | Blocker::FieldReleaseNotFiled => RepairClass::DeadEnd,
            Blocker::NoUpperRelation
            | Blocker::ParksWithoutASuspendForm
            | Blocker::WaitWhereAMachineCannotResume
            | Blocker::ReachesAnUnnameableCall
            | Blocker::CallsABodyThatNeedsAStack
            | Blocker::WaitsThroughAnUnawaitableCall
            | Blocker::ReleaseMayWait
            | Blocker::HoldsScopedStorageAcrossAWait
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
            | Blocker::FloatModesDiffer
            | Blocker::EscapesFrame
            | Blocker::OutlivesItsSlot
            | Blocker::SharesAHeapSlot
            | Blocker::CapturedHandleEndsEarlier
            | Blocker::ChoiceMixesOwners
            | Blocker::SlotMayHaveAnotherOwner
            | Blocker::LoanNoFlagFollows
            | Blocker::EnvironmentHeldElsewhere
            | Blocker::HandedOutPartHasNoCount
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
            | Blocker::ReturnedCallMayRaise
            | Blocker::QuotientTruncatedToIndex
            | Blocker::ConditionNotTwoLoadedValues
            | Blocker::ConditionFedByItsOwnResult
            | Blocker::ParameterPassedMutable
            | Blocker::ParameterReadInBody
            | Blocker::LoadedPointerMayBeNull
            | Blocker::BindingNullabilityNotProven
            | Blocker::CalledFromOutsideTheProgram
            | Blocker::FunctionAddressTaken
            | Blocker::ArenaValueOutlivesIteration
            | Blocker::ConstructorParksReceiver
            | Blocker::TraitSlotIsOpen
            | Blocker::HandleNeverClosed
            | Blocker::DisplacedValueShared
            | Blocker::DisplacedStoreUnplaced
            | Blocker::FieldWrittenOffSpine
            | Blocker::DisplacedOwnerUnproven
            | Blocker::StoredOffDeclaringBlock
            | Blocker::TemporaryHasNoName
            | Blocker::HolderHasNoDestructor
            | Blocker::LentToAnUnjoinedTask
            | Blocker::PartHeldElsewhere
            | Blocker::LoanSharedAcrossTurns
            | Blocker::LoanOwnerEndsFirst
            | Blocker::LoanTurnsNotHeldApart
            | Blocker::StorageOriginUnstated
            | Blocker::PassedReleaseRefused
            | Blocker::NoReaderTookTheValue
            | Blocker::DropFlagRefused
            | Blocker::ResultMayNameAnInput
            | Blocker::NeverReleased
            | Blocker::BodyNotFollowed => RepairClass::Premise,
        }
    }

    /// Whether a reader can act on this refusal: it names a premise to supply,
    /// rather than a choice, a dead end or a gap in what the pass examined.
    pub fn points_at_a_premise(self) -> bool {
        match self.repair_class() {
            RepairClass::Premise => true,
            RepairClass::DeadEnd => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reworded repair line, or a reclassified blocker, that disagrees with
    /// the other half is caught here rather than rendered to a reader.
    #[test]
    fn test_repair_class_agrees_with_how_the_repair_line_opens() {
        for blocker in Blocker::ALL {
            let opens_with_nothing = blocker.what_would_unblock().starts_with(NO_ACTION_OPENING);
            let dead_end = match blocker.repair_class() {
                RepairClass::DeadEnd => true,
                RepairClass::Premise => false,
            };
            assert_eq!(
                dead_end,
                opens_with_nothing,
                "{blocker:?}: {}",
                blocker.what_would_unblock()
            );
        }
    }

    #[test]
    fn test_points_at_a_premise_dead_ends_do_not() {
        for blocker in [
            Blocker::ObligationNeverPosed,
            Blocker::NothingToDo,
            Blocker::ProvenButNothingWouldUseIt,
            Blocker::LoadReadsTheRawSlot,
        ] {
            assert!(!blocker.points_at_a_premise(), "{blocker:?}");
        }
    }

    #[test]
    fn test_points_at_a_premise_a_supplied_premise_does() {
        for blocker in [
            Blocker::NoUpperRelation,
            Blocker::DivisorNotProvenPositive,
            Blocker::TripCountUnknown,
            Blocker::PassGatedOut,
        ] {
            assert!(blocker.points_at_a_premise(), "{blocker:?}");
        }
    }
}
