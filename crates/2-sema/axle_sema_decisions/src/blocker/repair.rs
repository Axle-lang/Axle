//! The repair a refusal points at — what a reader would have to make true.
//!
//! [`Blocker`] is the vocabulary a pass declines in; this is the answer derived
//! from it, one imperative line per variant. The split keeps the enum a
//! declaration a producer enumerates, and the answer a total function a
//! rendering surface calls.
//!
//! The `match` is exhaustive with no wildcard, so a variant added to the enum
//! without an answer breaks compilation: an unanswered refusal is a question the
//! journal can pose and never resolve.

use super::Blocker;

impl Blocker {
    /// One line, in the imperative: what a reader would have to make true.
    ///
    /// The point of the journal is that an answer is actionable. A blocker that
    /// only names itself sends the reader back to the pass's source, which is
    /// the trip this whole facility exists to save.
    pub fn what_would_unblock(self) -> &'static str {
        match self {
            Blocker::NoUpperRelation => {
                "relate the index to the bound (a guard, or a caller precondition)"
            }
            Blocker::IndexNotProvenNonNegative => {
                "prove the index non-negative (a guard, or a non-negative source)"
            }
            Blocker::ObligationNeverPosed => {
                "nothing — the access never reached the domain; report it"
            }
            Blocker::NoConvergence => "shrink the function, or report the non-convergence",
            Blocker::NoRecognisedLengthAccessor => {
                "give the container a size accessor the analysis recognises"
            }
            Blocker::CallBarrierForgetsTerm => {
                "move the access above the call, or give the callee a size effect"
            }
            Blocker::DominatingIndexVariableDiffers => {
                "index both accesses with the same variable, or guard this one directly"
            }
            Blocker::DominatingOffsetTooNarrow => {
                "place the wider access first, or guard this index directly"
            }
            Blocker::IndexOffsetNegative => {
                "give the index a provably non-negative offset, or guard this access directly"
            }
            Blocker::DominatingGuardWasElided => {
                "guard the dominating access, or guard this one directly"
            }
            Blocker::DominatingGuardOnAnotherArray => {
                "guard this access on the array it indexes"
            }
            Blocker::ControlFlowNotModelled => {
                "keep the access out of a `try` / `throw` / `defer` or an unmodelled loop, \
                 or accept the per-access guard"
            }
            Blocker::CoalesceOperandNotACall => {
                "apply `??` directly to the accessor call whose fault it handles"
            }
            Blocker::CalleeIsNotABoundedRead => {
                "call a container accessor recognised as a bounded read, whose out-of-range \
                 path is a single guarded element read"
            }
            Blocker::AccessorCallHasNoReceiver => {
                "call the accessor on a receiver — the opening substitutes it for `self`"
            }
            Blocker::AccessorGuardNotTheExpectedShape => {
                "shape the accessor's fault guard as `index < 0 || index >= length`"
            }
            Blocker::DivisorNotLiteral => {
                "make the divisor a literal, or accept the runtime division"
            }
            Blocker::DivisorNotProvenPositive => "guard the divisor positive before the division",
            Blocker::DivisorNotLoopInvariant => "hoist the divisor's assignment out of the loop",
            Blocker::TripCountUnknown => "give the loop a bound the trip-count analysis can read",
            Blocker::LoopContainsCall => "hoist the call, or accept the per-iteration guard",
            Blocker::BoundNotLoopInvariant => {
                "stop the body writing what the bound reads, or bind the bound before the loop"
            }
            Blocker::OperandIntervalTooWide => {
                "narrow the operand's range, or widen the target type"
            }
            Blocker::CastOutsideBoundedIndexSlot => {
                "nothing — a cast outside a bounded index slot is not a width claim"
            }
            Blocker::CandidateOverBudget => "reduce the candidate count, or raise the budget",
            Blocker::OpenWorld => "resolve the callee, or accept the conservative join",
            Blocker::CalleeEscapesEnumeration => {
                "call the callee only by a direct name the walk can list, from a body it can read"
            }
            Blocker::CalleeIsExported => {
                "drop the C export, or accept that no entry fact may be concluded"
            }
            Blocker::CallerNotRecorded => {
                "make every caller a body the solve records — no lambda, no unmodelled control flow"
            }
            Blocker::CallGraphNotBuilt => {
                "nothing — the call graph refused an edge it was handed; report it"
            }
            Blocker::BodyTooLarge => "shrink the body, or mark the function `inline` to ask anyway",
            Blocker::CalleeIsNotAFactory => {
                "reduce the body to a single `return new T(...)` over pure arguments"
            }
            Blocker::ArgumentNotDuplicable => {
                "bind the argument to a local first, and pass the local"
            }
            Blocker::FloatModesDiffer => {
                "give the caller and the callee the same `@float` mode"
            }
            Blocker::BodyNotAnalysable => {
                "nothing — a native body or a state machine has no shape to measure"
            }
            Blocker::SplitOutOfItsCaller => {
                "nothing — the branch left its caller so the caller could be folded"
            }
            Blocker::DeclaredCold => "drop `@heat(cold)` if the function is not rare",
            Blocker::DeclaredNeverInline => "drop `@inline(never)` to let the size rules decide",
            Blocker::EscapesFrame => {
                "stop the value escaping (do not return or store it), or accept the heap"
            }
            Blocker::OutlivesItsSlot => {
                "declare the local inside the loop, or stop overwriting it with new objects"
            }
            Blocker::SharesAHeapSlot => {
                "bind the new object and the other one to two names, or accept the heap"
            }
            Blocker::CapturedHandleEndsEarlier => {
                "capture a handle declared by the function itself and never assigned again"
            }
            Blocker::ChoiceMixesOwners => {
                "make every branch yield a new object, or bind the new one to a name first"
            }
            Blocker::SlotMayHaveAnotherOwner => {
                "fill every slot with a new object, and give none of them to another owner"
            }
            Blocker::LoanNoFlagFollows => {
                "give the lent value a name of its own, or copy the name before the store"
            }
            Blocker::EnvironmentHeldElsewhere => {
                "return a closure made here on every path, and keep it in one name"
            }
            Blocker::HandedOutPartHasNoCount => {
                "return the counted handle, and read the part from it in the caller"
            }
            Blocker::SizeNotStatic => "give the allocation a compile-time size",
            Blocker::HandleClassHasNoStorage => {
                "nothing — a handle class has no storage a tier could hold"
            }
            Blocker::TeardownHasNoDestructor => {
                "give the class a destructor the arena can register, or accept the heap"
            }
            Blocker::NothingToDo => "nothing — the pass had no opportunity in this program",
            Blocker::PassGatedOut => "enable the pass, or raise the optimisation level",
            Blocker::ProvenButNothingWouldUseIt => {
                "nothing — the bound holds and no consumer would read it"
            }
            Blocker::RecursionNotInTailPosition => {
                "make the recursive call the whole of what the function returns"
            }
            Blocker::ParameterOwnsItsArgument => {
                "borrow the parameter instead of taking ownership of it"
            }
            Blocker::NotEveryPathReturns => "return on every path out of the body",
            Blocker::SiblingPointerParameter => {
                "nothing — a second pointer parameter could name the same memory"
            }
            Blocker::AliasablePointee => {
                "pass an owned value rather than a shared, weak or borrowed one"
            }
            Blocker::RoleSetIncomplete => {
                "declare all five `@upsert` roles, one method each"
            }
            Blocker::SlotWriteMayMoveStorage => {
                "keep the method to element writes — no field store, allocation or teardown"
            }
            Blocker::MethodShapeNotCallable => {
                "match the shape the rewrite calls: `(self, slot, value)`, indexing with the slot"
            }
            Blocker::LoopNamesNoInduction => {
                "iterate with a single variable rather than a destructuring pattern"
            }
            Blocker::NoIndexedReadOverALocalArray => {
                "read an array element in the loop, through a plain local naming the array"
            }
            Blocker::AccessAlreadyWalksInStep => {
                "nothing — an in-step walk is already prefetched by the hardware"
            }
            Blocker::IndexIsNotAnArrayRead => {
                "index the table with an array of indices, read at the loop's own position"
            }
            Blocker::IndexArrayNotReadInStep => {
                "read the index array at a position affine in the loop variable"
            }
            Blocker::IndexWalkNotRematerialisable => {
                "index with plain arithmetic over the loop variable — no call, no load, no store"
            }
            Blocker::ElementTypeNotScalar => {
                "gather from a table of scalars rather than of owning values"
            }
            Blocker::IndexElementNotInteger => "hold the indices in an integer array",
            Blocker::BufferLengthNotEstablished => {
                "declare the buffer with `new T[n]`, or give the receiver an array type"
            }
            Blocker::ReceiverDeclaredInsideTheLoop => {
                "hoist the buffer's declaration out of the loop"
            }
            Blocker::InnerLoopNotProvenSmall => {
                "give the inner loop a literal bound within the small-trip limit, or accept the cap"
            }
            Blocker::TripCountBelowVectorFloor => {
                "nothing — a loop this short cannot repay a vector body"
            }
            Blocker::StridedScatterAccess => {
                "write the elements contiguously, or accept the scalar loop"
            }
            Blocker::PairShapeNotRecognised => {
                "bind the receiver and key to plain locals, and keep the two statements apart by inert code only"
            }
            Blocker::LoopShapeNotVectorisable => {
                "write the loop as `for i of lo..hi { d[i] = <expr over s_k[i]> }`"
            }
            Blocker::MaskReadAsValue => {
                "read the test only as a condition (`m ? x : y`, `if (m)`), and compare again where a number is wanted"
            }
            Blocker::ClauseReadsPlaceNothingElseReads => {
                "read that element in the left clause or in an unconditional load of the iteration, so every lane may read it"
            }
            Blocker::FlagNotATest => {
                "bind the `bool` once to a comparison (joined with `&&`, `||`, `!`) and read it only as a condition"
            }
            Blocker::LoopStartNotANonNegativeLiteral => {
                "start the loop at a non-negative literal, or accept the per-access guards"
            }
            Blocker::LocalIdSpaceExhausted => {
                "nothing — the function has no local id left to mint; report it"
            }
            Blocker::ClassHasNoConstructor => "write a constructor that writes every field",
            Blocker::ConstructorLeavesAFieldUnwritten => {
                "write every field in every constructor before it returns"
            }
            Blocker::StoreNotProvenUnique => {
                "store a fresh `new` object, or move it in with `own`; otherwise the class \
                 is counted and its last holder frees it"
            }
            Blocker::ClassLayoutIsFrozen => {
                "hold the object through a `Shared<T>` the program writes, or stop storing \
                 one instance in two places"
            }
            Blocker::ParameterRetainsReference => {
                "stop the callee keeping the parameter (no return, store, forward, spawn or capture of it)"
            }
            Blocker::ArgumentNotStable => {
                "bind the argument to a local before the call, so the caller keeps its reference"
            }
            Blocker::NoObservedCallSite => {
                "call the function directly by name from a body the pass reads; a method, constructor or trait slot keeps the default"
            }
            Blocker::AliasReadMoreThanOnce => {
                "read the alias once, as a projection receiver, or read the source instead"
            }
            Blocker::AliasNotReadAsProjectionReceiver => {
                "use the alias only as the receiver of a field or element read"
            }
            Blocker::AliasRepointed => "do not assign the alias after declaring it",
            Blocker::AliasSourceRepointed => {
                "do not assign the source binding while the alias is alive"
            }
            Blocker::AliasSourceReadByConsumer => {
                "do not pass, return, spawn or transition the source while the alias is alive"
            }
            Blocker::TraitObjectHasNoCountedRelease => {
                "store a fresh or moved object in the trait-typed slot, or hold the object by \
                 its concrete class"
            }
            Blocker::SignatureSharedWithIndirectCallers => {
                "call the function by name only: no function value, trait slot, `spawn` or \
                 constructor reaching it"
            }
            Blocker::FunctionCallsItself => {
                "split the recursion from the function that takes the struct"
            }
            Blocker::ParameterWrittenInBody => {
                "copy the struct into a local before writing it, or declare the parameter `mut`"
            }
            Blocker::ParameterAddressTaken => {
                "read the fields the callee needs, instead of lending the struct or a part of it"
            }
            Blocker::ParameterCapturedByClosure => {
                "copy the fields the closure needs into locals first"
            }
            Blocker::StructFitsInArgumentRegisters => {
                "nothing — a struct this small is cheaper in registers than behind a pointer"
            }
            Blocker::OperandTypesDiffer => {
                "cast the dividend to the type of the remainder before the `%`, so both read one integer type"
            }
            Blocker::DivisorNotMersenne => {
                "divide by a literal `2^k - 1` with `k >= 2` (3, 7, 15, …, 2147483647), or accept the runtime division"
            }
            Blocker::DivisorShiftOutsideWidth => {
                "take the remainder in an integer type wider than `k` bits, or accept the runtime division"
            }
            Blocker::DividendRangeNotProven => {
                "bound the dividend where `range` can read it: a mask, a guard, or a non-negative source"
            }
            Blocker::DividendOutsideExactWindow => {
                "prove the dividend non-negative and below `2^(2k) - 1`, with a sum the type holds: a mask, a smaller factor or a wider type"
            }
            Blocker::DividendNotCheapToRepeat => {
                "bind the dividend to a local first and take the remainder of the local, or shrink it to a few effect-free operations"
            }
            Blocker::NoRecognisedGrowShape => {
                "write the grow in one block as `let old = place; place = new T[n]; <copy>; free_array(old)`, or as `let new = new T[n]; <copy>; free_array(place); place = new`"
            }
            Blocker::ReleaseCarriesElementCleanup => {
                "nothing — `realloc` moves elements and cannot run a per-element teardown, so a buffer of owning elements keeps its copy and its release"
            }
            Blocker::AllocationTierCannotRealloc => {
                "allocate the replacement from the heap — no arena, stack or huge tier — and zero-fill it only when its elements own nothing"
            }
            Blocker::CopyNotALeadingPrefix => {
                "copy the old buffer into the new one as a bulk copy of `0..n`, or a `while (i < n)` or `for (i of 0..n)` loop whose body is only `new[i] = old[i]`, stepping by one"
            }
            Blocker::CopyCounterNotProvenZero => {
                "set the copy counter to the literal `0` in the last statement before the loop that names it"
            }
            Blocker::ReplacementAllocationNotAdjacent => {
                "allocate the replacement right before the copy, with only plain bindings of pure arithmetic between them"
            }
            Blocker::CheckedCountMovesBeforeTheAllocation => {
                "make the copy count a literal or a signed local that nothing between the allocation and the copy writes"
            }
            Blocker::OldBufferStillNamed => {
                "stop naming the old buffer, or its snapshot, anywhere in the block but the grow itself"
            }
            Blocker::CountRangeNotProven => {
                "bound the count where `range` can read it: a literal, a mask, a guard, or a length"
            }
            Blocker::CountMayBeNegative => {
                "prove the count non-negative: a guard, or a non-negative source"
            }
            Blocker::CountNotBoundedAbove => {
                "give the count a finite upper bound: a literal, a mask, or a guard `n <= limit`"
            }
            Blocker::BodyHoldsLoop => {
                "take the loop out of the function, or accept that a loop may never end and so stays unclassified"
            }
            Blocker::BodyMayUnwind => {
                "move the `throw`, `try` or `defer` into a caller, or accept the unclassified body"
            }
            Blocker::BodyReleasesStorage => {
                "move the release out of the function, or accept that a body that frees keeps the conservative effect"
            }
            Blocker::BodySynchronizes => {
                "move the `synchronized` region into a caller, or accept the conservative effect"
            }
            Blocker::BodyHoldsOpaqueStatement => {
                "flatten the nested block, or move the `unsafe` region, nested item or `super(...)` call out of the body"
            }
            Blocker::BodyWritesMemory => {
                "move the write into a caller, or accept that a writing body keeps the conservative effect"
            }
            Blocker::CalleeHasNoSummary => {
                "call a function by name whose own body is classified and writes nothing; a method, trait, builtin or indirect call has no summary"
            }
            Blocker::ExpressionNotEffectFree => {
                "reduce the expression to arithmetic, a read through a place, or a call the pass can summarise"
            }
            Blocker::PatternReadsMemory => {
                "match on integer, bool, char or `null` patterns, or move the string or struct match out of the function"
            }
            Blocker::NativeNotWhitelisted => {
                "nothing — a foreign body is claimed only for a libm symbol; the runtime symbols are claimed by the backend's own catalogue"
            }
            Blocker::BodyResetsArena => {
                "keep the arena out of the function, so no reset runs at its exit"
            }
            Blocker::BodyRunsOpaqueCode => {
                "move the `spawn`, `await` or coroutine creation into a caller"
            }
            Blocker::CalleeTargetUnresolved => {
                "call the function by name, so the call graph can follow it, instead of a trait slot, function value or import"
            }
            Blocker::CalleeMayFree => {
                "make the callee the detail names free nothing, or call it from a function that does not need `nofree`"
            }
            Blocker::SomePathLeavesNormally => {
                "make every path of the function throw, or declare it `@heat(cold)`"
            }
            Blocker::BothArmsLeaveColdly => {
                "nothing — a weight steers one arm, and both of these are the unlikely one"
            }
            Blocker::ArgumentNotByValueScalar => {
                "pass the callee scalars only, or read what it needs out of the aggregate into locals first"
            }
            Blocker::ReturnedCallMayRaise => {
                "return a call that cannot raise: catch the failure inside the callee"
            }
            Blocker::QuotientTruncatedToIndex => {
                "keep the quotient at its own width, or accept the hardware division under the truncating cast"
            }
            Blocker::BranchOutsideAnyLoop => {
                "nothing — outside a loop the branch runs once per call, and a hint would not repay itself"
            }
            Blocker::ConditionNotTwoLoadedValues => {
                "order two values read from memory, with `<`, `<=`, `>` or `>=`, rather than a value against a name or an equality"
            }
            Blocker::ConditionFedByItsOwnResult => {
                "compare values the arms do not assign; a running minimum is a loop-carried chain a select would slow"
            }
            Blocker::ParameterPassedMutable => {
                "declare the parameter without `mut`, so it addresses a value the body cannot write"
            }
            Blocker::ParameterReadInBody => {
                "stop the body reading through the parameter, or writing deeper than a direct store into it"
            }
            Blocker::DynamicArrayLengthHeaderIsRead => {
                "nothing — a dynamic array's bounds guard reads its length header, so a write through it is never write-only"
            }
            Blocker::ParameterTypeHasNoCaptureGuarantee => {
                "nothing — an array, function value, future or raw pointer is not a reference whose capture can be proven absent"
            }
            Blocker::LoadedPointerMayBeNull => {
                "declare the field without `| null` if it is never null, or accept the load without the assumption"
            }
            Blocker::LoadReadsTheRawSlot => {
                "nothing — a teardown or refcount read must be allowed to see the zero of a fresh instance"
            }
            Blocker::BindingNullabilityNotProven => {
                "prove the binding non-null: assign it a fresh object, or guard it with a null test"
            }
            Blocker::CalledFromOutsideTheProgram => {
                "drop the `extern \"C\"` export, or accept that the function keeps the C convention"
            }
            Blocker::FunctionAddressTaken => {
                "call the function by name only: no function value, dispatch row or spawn target holding it"
            }
            Blocker::CalledThroughOtherLowerers => {
                "nothing — a constructor, destructor or method is also called outside the call lowerer, which only the C convention serves"
            }
            Blocker::ArenaValueOutlivesIteration => {
                "keep the arena value in a local the body declares, or stop the route the detail names"
            }
            Blocker::ElementsOwnResources => {
                "nothing — an element that owns storage is released slot by slot, which neither a frame nor an arena does"
            }
            Blocker::BufferGrownByRealloc => {
                "nothing — a block the compiler grows with `realloc` stays on the heap, which the arena cannot resize"
            }
            Blocker::BufferStoredInDynamicSlot => {
                "nothing — a buffer stored into a `T[]` slot outlives the frame that built it"
            }
            Blocker::ParksWithoutASuspendForm => {
                "wait through a verb that has a suspend form, or move the call into a body reached through `spawn`"
            }
            Blocker::WaitWhereAMachineCannotResume => {
                "wait before the protected scope, and pass the value in"
            }
            Blocker::ReachesAnUnnameableCall => {
                "call the function by name rather than through a function value"
            }
            Blocker::CallsABodyThatNeedsAStack => {
                "reach the callee through `spawn` and `await` its future, or make it a machine: its own record names why it is not one"
            }
            Blocker::WaitsThroughAnUnawaitableCall => {
                "move the wait into a free function called by name, which a machine can await"
            }
            Blocker::NoBodyToCopy => {
                "nothing — a machine is a copy of a body this program writes, and this function has none"
            }
            Blocker::ReleaseMayWait => {
                "keep the wait out of the destructor, or the object out of the function"
            }
            Blocker::HoldsScopedStorageAcrossAWait => {
                "move the arena or the closure into a function that does not wait"
            }
            Blocker::ConstructorParksReceiver => {
                "keep `self` inside the constructor: store it nowhere another object can read"
            }
            Blocker::ConstructorUnread => {
                "nothing — a constructor this build cannot read is never proven"
            }
            Blocker::TraitSlotIsOpen => {
                "type the slot with the concrete class"
            }
            Blocker::NoEscapeVerdict => {
                "nothing — the walk leaves a site it has no verdict for"
            }
            Blocker::NativeOwnsStorage => {
                "nothing — the native routine releases what it owns"
            }
            Blocker::HandleNeverClosed => {
                "await, join or close the handle before its name goes"
            }
            Blocker::DisplacedValueShared => {
                "keep the value in the field alone: read it out without keeping a second name \
                 for it"
            }
            Blocker::DisplacedStoreUnplaced => {
                "write the store as a statement of its own, on a receiver read without a call"
            }
            Blocker::FieldWrittenOffSpine => {
                "store the field in the constructor's own statement list"
            }
            Blocker::DisplacedOwnerUnproven => {
                "give the target a value it alone holds before the store"
            }
            Blocker::StoredOffDeclaringBlock => {
                "declare the name in the block that stores into it"
            }
            Blocker::TemporaryHasNoName => {
                "bind the value to a name before it is read or lent"
            }
            Blocker::HolderHasNoDestructor => {
                "declare a `drop()` on the class that holds the field"
            }
            Blocker::LentToAnUnjoinedTask => {
                "await the task on every path before the function ends"
            }
            Blocker::PartHeldElsewhere => {
                "give the part away before the object is replaced, or copy what is read of it"
            }
            Blocker::NoSingleReleaser => {
                "nothing — the compiler refuses this program as its own defect"
            }
            Blocker::FieldReleaseNotFiled => {
                "nothing — a release the walk owed and never filed is a gap in the compiler"
            }
            Blocker::LoanSharedAcrossTurns => {
                "declare the name outside the loop, or give each turn a value of its own"
            }
            Blocker::LoanOwnerEndsFirst => {
                "declare the value in the block of the name that keeps reading it"
            }
            Blocker::LoanTurnsNotHeldApart => {
                "keep the values that trade names in the loop from leaving the function"
            }
            Blocker::StorageOriginUnstated => {
                "bind a value this body creates, or one a callee hands over on every return"
            }
            Blocker::PassedReleaseRefused => {
                "store into a name that owns its value alone"
            }
            Blocker::NoReaderTookTheValue => {
                "read the old value into a name of the block that stores over it"
            }
            Blocker::DropFlagRefused => {
                "hand the value on by statements of the block that declares it"
            }
            Blocker::ResultMayNameAnInput => {
                "return a new value on every path, or `self` on every path"
            }
            Blocker::NeverReleased => "`drop` the value, or give it a name that owns it",
            Blocker::ReleasedTwice => {
                "nothing to write in the source: the compiler released one value twice"
            }
            Blocker::BodyNotFollowed => {
                "move the `try`, the `defer` or the jump inside an expression to a function \
                 of its own"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// Two spaces in a row: what a sentence continued over a source line keeps
    /// of that line's indentation when its continuation mark is lost.
    const RUN_OF_SPACES: &str = "  ";

    /// The answers written over several source lines read as one sentence. A
    /// lost continuation leaves the next line's indentation inside the line the
    /// journal prints.
    #[test]
    fn test_answers_written_over_several_source_lines_carry_no_run_of_spaces() {
        let continued = [
            Blocker::StoreNotProvenUnique,
            Blocker::ClassLayoutIsFrozen,
            Blocker::TraitObjectHasNoCountedRelease,
        ];
        for blocker in continued {
            let answer = blocker.what_would_unblock();
            assert!(!answer.contains(RUN_OF_SPACES), "{blocker:?}: {answer}");
        }
    }

    /// A refusal that is a choice or a dead end opens its answer with `nothing`,
    /// so the reader does not go looking for a premise the pass never lacked.
    #[test]
    fn test_what_would_unblock_no_action_answers_open_with_nothing() {
        let no_action = [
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
        ];
        for blocker in no_action {
            let answer = blocker.what_would_unblock();
            assert!(answer.starts_with("nothing"), "{blocker:?}: {answer}");
        }
    }

    #[test]
    fn test_what_would_unblock_divisor_not_proven_positive_asks_for_a_guard() {
        assert_eq!(
            Blocker::DivisorNotProvenPositive.what_would_unblock(),
            "guard the divisor positive before the division"
        );
    }

    #[test]
    fn test_what_would_unblock_alias_repointed_asks_for_no_later_assignment() {
        assert_eq!(
            Blocker::AliasRepointed.what_would_unblock(),
            "do not assign the alias after declaring it"
        );
    }

    /// The accessor's fault guard is the one shape the opening can splice, so
    /// the answer must name that exact condition.
    #[test]
    fn test_what_would_unblock_accessor_guard_shape_names_the_in_range_condition() {
        assert_eq!(
            Blocker::AccessorGuardNotTheExpectedShape.what_would_unblock(),
            "shape the accessor's fault guard as `index < 0 || index >= length`"
        );
    }

    #[test]
    fn test_what_would_unblock_method_shape_names_the_call_the_rewrite_emits() {
        assert_eq!(
            Blocker::MethodShapeNotCallable.what_would_unblock(),
            "match the shape the rewrite calls: `(self, slot, value)`, indexing with the slot"
        );
    }

    /// A continuation line's indentation must be dropped, not kept, so the
    /// joined answer reads as one sentence with single spaces.
    #[test]
    fn test_what_would_unblock_control_flow_answer_joins_its_lines_into_one_sentence() {
        assert_eq!(
            Blocker::ControlFlowNotModelled.what_would_unblock(),
            "keep the access out of a `try` / `throw` / `defer` or an unmodelled loop, or accept the per-access guard"
        );
    }

    #[test]
    fn test_what_would_unblock_store_answer_joins_its_lines_into_one_sentence() {
        assert_eq!(
            Blocker::StoreNotProvenUnique.what_would_unblock(),
            "store a fresh `new` object, or move it in with `own`; otherwise the class is counted and its last holder frees it"
        );
    }

    #[test]
    fn test_what_would_unblock_frozen_layout_answer_joins_its_lines_into_one_sentence() {
        assert_eq!(
            Blocker::ClassLayoutIsFrozen.what_would_unblock(),
            "hold the object through a `Shared<T>` the program writes, or stop storing one instance in two places"
        );
    }

    #[test]
    fn test_what_would_unblock_trait_object_answer_joins_its_lines_into_one_sentence() {
        assert_eq!(
            Blocker::TraitObjectHasNoCountedRelease.what_would_unblock(),
            "store a fresh or moved object in the trait-typed slot, or hold the object by its concrete class"
        );
    }

    /// The remainder-fold, buffer-growth and array-count refusals each say what
    /// to supply, and no two say the same thing.
    #[test]
    fn test_what_would_unblock_fold_growth_and_count_blockers_are_distinct() {
        let blockers = [
            Blocker::OperandTypesDiffer,
            Blocker::DivisorNotMersenne,
            Blocker::DivisorShiftOutsideWidth,
            Blocker::DividendRangeNotProven,
            Blocker::DividendOutsideExactWindow,
            Blocker::DividendNotCheapToRepeat,
            Blocker::NoRecognisedGrowShape,
            Blocker::ReleaseCarriesElementCleanup,
            Blocker::AllocationTierCannotRealloc,
            Blocker::CopyNotALeadingPrefix,
            Blocker::CopyCounterNotProvenZero,
            Blocker::ReplacementAllocationNotAdjacent,
            Blocker::CheckedCountMovesBeforeTheAllocation,
            Blocker::OldBufferStillNamed,
            Blocker::CountRangeNotProven,
            Blocker::CountMayBeNegative,
            Blocker::CountNotBoundedAbove,
        ];
        let answers: HashSet<&str> = blockers
            .into_iter()
            .map(Blocker::what_would_unblock)
            .collect();
        assert_eq!(answers.len(), blockers.len());
    }

    /// The effect, free and cold refusals each say what to change, and no two say
    /// the same thing.
    #[test]
    fn test_what_would_unblock_effect_free_and_cold_blockers_are_distinct() {
        let blockers = [
            Blocker::BodyHoldsLoop,
            Blocker::BodyMayUnwind,
            Blocker::BodyReleasesStorage,
            Blocker::BodySynchronizes,
            Blocker::BodyHoldsOpaqueStatement,
            Blocker::BodyWritesMemory,
            Blocker::CalleeHasNoSummary,
            Blocker::ExpressionNotEffectFree,
            Blocker::PatternReadsMemory,
            Blocker::NativeNotWhitelisted,
            Blocker::BodyResetsArena,
            Blocker::BodyRunsOpaqueCode,
            Blocker::CalleeTargetUnresolved,
            Blocker::CalleeMayFree,
            Blocker::SomePathLeavesNormally,
            Blocker::BothArmsLeaveColdly,
        ];
        let answers: HashSet<&str> = blockers
            .into_iter()
            .map(Blocker::what_would_unblock)
            .collect();
        assert_eq!(answers.len(), blockers.len());
    }

    /// The call-shape, attribute and arena-scope refusals each say what to
    /// change, and no two say the same thing.
    #[test]
    fn test_what_would_unblock_call_shape_attribute_and_scope_blockers_are_distinct() {
        let blockers = [
            Blocker::ArgumentNotByValueScalar,
            Blocker::ReturnedCallMayRaise,
            Blocker::QuotientTruncatedToIndex,
            Blocker::BranchOutsideAnyLoop,
            Blocker::ConditionNotTwoLoadedValues,
            Blocker::ConditionFedByItsOwnResult,
            Blocker::ParameterPassedMutable,
            Blocker::ParameterReadInBody,
            Blocker::DynamicArrayLengthHeaderIsRead,
            Blocker::ParameterTypeHasNoCaptureGuarantee,
            Blocker::LoadedPointerMayBeNull,
            Blocker::LoadReadsTheRawSlot,
            Blocker::BindingNullabilityNotProven,
            Blocker::CalledFromOutsideTheProgram,
            Blocker::FunctionAddressTaken,
            Blocker::CalledThroughOtherLowerers,
            Blocker::ArenaValueOutlivesIteration,
            Blocker::ElementsOwnResources,
            Blocker::BufferGrownByRealloc,
            Blocker::BufferStoredInDynamicSlot,
            Blocker::ParksWithoutASuspendForm,
            Blocker::WaitWhereAMachineCannotResume,
            Blocker::ReachesAnUnnameableCall,
            Blocker::CallsABodyThatNeedsAStack,
            Blocker::WaitsThroughAnUnawaitableCall,
            Blocker::NoBodyToCopy,
            Blocker::ReleaseMayWait,
            Blocker::HoldsScopedStorageAcrossAWait,
        ];
        let answers: HashSet<&str> = blockers
            .into_iter()
            .map(Blocker::what_would_unblock)
            .collect();
        assert_eq!(answers.len(), blockers.len());
    }

    /// A refusal that is a choice opens its answer with `nothing`.
    #[test]
    fn test_what_would_unblock_effect_and_cold_dead_ends_open_with_nothing() {
        for blocker in [Blocker::NativeNotWhitelisted, Blocker::BothArmsLeaveColdly] {
            let answer = blocker.what_would_unblock();
            assert!(answer.starts_with("nothing"), "{blocker:?}: {answer}");
        }
    }

    /// Refusals with different missing premises get different answers, so the
    /// journal's repair line tells them apart.
    #[test]
    fn test_what_would_unblock_distinct_premises_get_distinct_answers() {
        let blockers = [
            Blocker::NoUpperRelation,
            Blocker::IndexNotProvenNonNegative,
            Blocker::DivisorNotProvenPositive,
            Blocker::DivisorNotLoopInvariant,
            Blocker::TripCountUnknown,
            Blocker::LoopContainsCall,
            Blocker::OpenWorld,
            Blocker::CalleeIsExported,
            Blocker::DeclaredCold,
            Blocker::DeclaredNeverInline,
        ];
        let answers: HashSet<&str> = blockers
            .into_iter()
            .map(Blocker::what_would_unblock)
            .collect();
        assert_eq!(answers.len(), blockers.len());
    }
}
