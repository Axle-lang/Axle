//! The repair a refusal points at — what a reader would have to make true.
//!
//! [`Blocker`](super::Blocker) is the vocabulary a pass declines in; this is the
//! answer derived from it, one imperative line per variant. The split keeps the
//! enum a declaration a producer enumerates, and the answer a total function a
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
            Blocker::BodyTooLarge => "shrink the body, or mark the function `inline` to ask anyway",
            Blocker::CalleeIsNotAFactory => {
                "reduce the body to a single `return new T(...)` over pure arguments"
            }
            Blocker::ArgumentNotDuplicable => {
                "bind the argument to a local first, and pass the local"
            }
            Blocker::BodyNotAnalysable => {
                "nothing — a native or async body has no shape to measure"
            }
            Blocker::SplitOutOfItsCaller => {
                "nothing — the branch left its caller so the caller could be folded"
            }
            Blocker::DeclaredCold => "drop `@heat(cold)` if the function is not rare",
            Blocker::DeclaredNeverInline => "drop `@inline(never)` to let the size rules decide",
            Blocker::EscapesFrame => {
                "stop the value escaping (do not return or store it), or accept the heap"
            }
            Blocker::SizeNotStatic => "give the allocation a compile-time size",
            Blocker::HandleClassHasNoStorage => {
                "nothing — a handle class has no storage a tier could hold"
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
                "store a fresh or moved object in the `dyn` slot, or hold the object by its \
                 concrete class"
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
}
