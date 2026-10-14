//! Why a pass **refused** — the mirror of [`Reason`](crate::Reason).
//!
//! `Reason` answers "under which rule does this fact hold". Nothing answered
//! "which rule did this site fail". The two are not the same enumeration and
//! must not be one: putting a `Reason` on a fact nobody proved would read as a
//! proof, and `Reason::Conservative` — the only value available for an
//! unproven fact today — cannot distinguish *examined and refused* from *never
//! examined*. That collapse is what makes "why didn't this optimise?" a
//! source-reading exercise instead of a query.
//!
//! A blocker names the **missing premise**, never the symptom. "The bound was
//! not proven" is a symptom; "the index was never proven non-negative" is the
//! premise a reader can go and supply.

/// The premise a pass needed and did not have.
///
/// Enumerated rather than a string for the same reason [`Reason`] is: two
/// passes would spell the same missing premise differently, a renamed rule
/// would leave stale text behind, and nothing would notice. A pass whose
/// refusal has no variant here adds one — that is a change to a type, so it
/// surfaces at every site that enumerates blockers.
///
/// [`Reason`]: crate::Reason
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Blocker {
    // ── the index / bound family ──────────────────────────────────────────
    /// No relation places the index below the bound at this point.
    NoUpperRelation,
    /// Nothing proves the index non-negative, so only the upper half holds.
    IndexNotProvenNonNegative,
    /// The access was never lifted into the domain at all — a dataflow gap,
    /// not a refused obligation. Distinguished on purpose: one is a missing
    /// relation, the other a missing *question*.
    ObligationNeverPosed,
    /// The unit's dataflow did not converge, so nothing it holds is trusted.
    NoConvergence,
    /// The container's size has no recognised accessor, so no ceiling bounds it.
    NoRecognisedLengthAccessor,
    /// A call between the guard and the access forgets what the guard proved.
    CallBarrierForgetsTerm,
    /// A dominating guard exists on the access's own array but over a
    /// **different index variable**, so its proven bound says nothing about the
    /// index this access uses.
    DominatingIndexVariableDiffers,
    /// A dominating guard on the same array and index variable covers a
    /// **smaller** index offset, so its bound does not reach this access's.
    DominatingOffsetTooNarrow,
    /// The access's own index offset is negative, so its **lower** bound is not
    /// established and no dominating guard can discharge it.
    IndexOffsetNegative,
    /// The only dominating access on the same array and index variable carries
    /// no guard of its own — it was elided or written unchecked — so there is no
    /// predicate for this access to stand behind.
    DominatingGuardWasElided,
    /// A dominating guard exists but on a **different array**, so the length it
    /// proved is not the length this access indexes.
    DominatingGuardOnAnotherArray,
    /// The body holds a construct the structured dominance walk does not model —
    /// a `try` / `throw` / `defer`, a C-style loop, a cleanup — so no block
    /// dominance can be established and no guard may be elided.
    ControlFlowNotModelled,

    // ── the conditional-fault family ──────────────────────────────────────
    /// The `??` left operand is not a call, so there is no accessor whose fault
    /// guard could be opened in its place.
    CoalesceOperandNotACall,
    /// The callee is not a recognised bounded-read accessor, so it has no guard
    /// or happy path to splice into the `??`.
    CalleeIsNotABoundedRead,
    /// The accessor call carries no receiver actual, so there is nothing to
    /// substitute for `self` in the opened guard.
    AccessorCallHasNoReceiver,
    /// The accessor's fault guard is not the `index < 0 || index >= length`
    /// shape the opening splices, so there is no in-range condition to build.
    AccessorGuardNotTheExpectedShape,

    // ── the divisor family ────────────────────────────────────────────────
    /// The divisor is not a literal, so no strength reduction applies.
    DivisorNotLiteral,
    /// Nothing proves the divisor positive, so the sign-correction stays.
    DivisorNotProvenPositive,
    /// The divisor is assigned inside the loop, so its reciprocal cannot be
    /// hoisted to the preheader.
    DivisorNotLoopInvariant,

    // ── the loop family ───────────────────────────────────────────────────
    /// The trip count is unknown, so nothing sized by it can be decided.
    TripCountUnknown,
    /// The loop body contains a call, which may do anything to the terms the
    /// hoist would rely on.
    LoopContainsCall,
    /// The loop's bound is re-evaluated every iteration but would be prechecked
    /// once, and the body writes a place it reads — so the prechecked value is
    /// not the value the later iterations run against.
    BoundNotLoopInvariant,

    // ── the width / narrowing family ──────────────────────────────────────
    /// The operand's interval does not fit the target type's window.
    OperandIntervalTooWide,
    /// A truncation outside the index slot of a discharged bounded call, which
    /// no width premise covers. The scheme excludes it *before* any width
    /// decision — a deliberately lossy cast never reaches one — so no pass
    /// files this: it names the category the scheme leaves uncovered, not a
    /// refusal any site makes.
    CastOutsideBoundedIndexSlot,

    // ── the whole-program family ──────────────────────────────────────────
    /// The candidate set exceeded its budget and was discarded whole.
    CandidateOverBudget,
    /// The program is open-world at this point (an unresolved callee), so no
    /// closed-set join is available.
    OpenWorld,
    /// The callee's call sites cannot all be listed from the program text — a
    /// function value, an override, a trait slot, or a body the walk cannot
    /// read — so the recorded sites are a strict subset of the real callers.
    CalleeEscapesEnumeration,
    /// The callee is a C-exported symbol, callable by code this compilation does
    /// not contain, so no walk of the program lists its callers.
    CalleeIsExported,
    /// A caller's body is not one the solve records — a control-flow shape the
    /// builder refuses, an async frame, a carried generic body, or a lambda
    /// body — so its calls are missing from the list an entry fact rests on.
    CallerNotRecorded,

    // ── the inlining family ───────────────────────────────────────────────
    /// The body, once every unconditionally-inlined callee is folded in,
    /// exceeds the threshold.
    BodyTooLarge,
    /// The body is opaque to this analysis — a native shim has none, and an
    /// async body is a coroutine machine after lowering.
    BodyNotAnalysable,
    /// The body was moved out of its caller so the caller folds small;
    /// folding it back would undo the move.
    SplitOutOfItsCaller,
    /// The source declared the function rarely run (`@heat(cold)`), so it stays
    /// out of line.
    DeclaredCold,
    /// The source declared `@inline(never)`, so the function stays out of line.
    DeclaredNeverInline,
    /// The callee's body is not a single returned owned allocation, which is
    /// the only shape whose splice invents no ownership edge at the caller.
    CalleeIsNotAFactory,
    /// An argument would be duplicated once per parameter read, so it has to
    /// be safe both to evaluate twice and to drop — and this one is not.
    ArgumentNotDuplicable,

    // ── the allocation family ─────────────────────────────────────────────
    /// The value outlives the frame, so no stack or arena tier can hold it.
    EscapesFrame,
    /// The byte size is not known at compile time, so no fixed-size tier
    /// applies.
    SizeNotStatic,
    /// A stdlib handle class has no struct to place anywhere: its value is a
    /// registry id an FFI call hands back, so no tier applies to it.
    HandleClassHasNoStorage,

    // ── the tail-recursion family ─────────────────────────────────────────
    /// The function calls itself, but never in tail position: a caller frame
    /// still has work to do when the callee returns, so the call cannot become
    /// a jump back to the top.
    RecursionNotInTailPosition,
    /// A parameter takes ownership of its argument (`own`), so the call moves
    /// the argument rather than borrowing it.
    ///
    /// What that costs differs by who is asking, and each producer says so in
    /// its `detail`: tail-recursion elimination cannot overwrite the
    /// parameter's shadow with the next iteration's value (the referent the
    /// callee was responsible for would be dropped on the floor), and factory
    /// inlining cannot splice the body (the move would land in the caller's
    /// scope, where the user never wrote it).
    ParameterOwnsItsArgument,
    /// Some path out of the body falls through rather than returning. The
    /// rewrite turns the body into a `while(true)`, which can only be left by a
    /// `return`, so a fall-through path would loop forever.
    NotEveryPathReturns,

    // ── the parameter-ABI family ──────────────────────────────────────────
    /// Another pointer parameter of the same function could name the same
    /// memory, so neither can be announced as non-aliasing.
    SiblingPointerParameter,
    /// The parameter is a pointer the caller may still reach — a shared or weak
    /// handle, an arena reference, a borrow — so it is not a unique owner even
    /// when it is the function's only pointer.
    AliasablePointee,

    // ── the slot-fusion family ────────────────────────────────────────────
    /// The container did not declare all five upsert roles, or two of its
    /// methods claim the same one.
    RoleSetIncomplete,
    /// The method that runs with a slot in hand is not proven to leave that
    /// slot addressing what it addressed: it stores a whole field, allocates,
    /// frees, or calls something that does.
    SlotWriteMayMoveStorage,
    /// The declared method cannot be called the way the rewrite emits the call
    /// — its arity, its parameter types, or which parameter carries the slot
    /// disagrees with the shape the rewrite was written against.
    MethodShapeNotCallable,
    /// The container is fusable but this pair is not the shape the rewrite
    /// recognises.
    PairShapeNotRecognised,

    // ── the cache-hint family ─────────────────────────────────────────────
    /// The loop destructures its iteration value, so it names no single
    /// induction variable — and every question below is asked *of* one.
    LoopNamesNoInduction,
    /// The body holds no `table[…]` read whose table is a plain local. There is
    /// nothing here shaped like a gather to look ahead of.
    NoIndexedReadOverALocalArray,
    /// The address walks in step with the loop, so the hardware prefetcher
    /// already has the line and the hint would cost without buying anything.
    AccessAlreadyWalksInStep,
    /// The index is unpredictable but is not itself an array read, so there is
    /// no value at `i + D` to look up: `table[v]` has one `v`, not a sequence.
    IndexIsNotAnArrayRead,
    /// The index array is itself read at an unpredictable position, so the
    /// lookahead cannot be re-materialised — knowing it would mean running the
    /// loop forward, which is the thing being anticipated.
    IndexArrayNotReadInStep,
    /// The index array is read at a position the loop determines, but through an
    /// expression that cannot be **evaluated a second time**: a call, a store, an
    /// allocation, a load. The lookahead is built by re-emitting that expression
    /// twice more, so anything but pure arithmetic over the loop variable would
    /// be run three times per iteration instead of once.
    IndexWalkNotRematerialisable,
    /// The table's elements own something. A prefetch reads nothing and touches
    /// no refcount, but an owning element type means the receiver's own
    /// indexing carries teardown decisions the hint has no reason to open.
    ElementTypeNotScalar,
    /// The index array's elements are not integers, so they are not indices.
    IndexElementNotInteger,
    /// Nothing establishes the buffer's element count: no length stamp, and no
    /// declaring allocation to recover one from. Without it there is no extent
    /// to weigh against the host's cache, and no bound to clamp into.
    BufferLengthNotEstablished,
    /// The table or the index array is declared **inside** the loop body, and
    /// the hint goes at the top of that body — above the declaration. The name
    /// is not in scope where the hint would read it.
    ReceiverDeclaredInsideTheLoop,

    // ── the schedule family (reported for every pass, by the observer) ────
    /// The pass ran over the whole program and left every decision field as it
    /// found it. Not a failure — most passes do this most of the time — but it
    /// is the answer to "which pass stopped touching my program".
    NothingToDo,
    /// The pass was gated out of this pipeline and did not run at all.
    /// Distinct from running and changing nothing: one is a configuration, the
    /// other is the program.
    PassGatedOut,

    // ── the announcement family ───────────────────────────────────────────
    /// The bound is real but inert: nothing downstream compares, branches on
    /// or indexes with the value, so announcing it would cost instructions and
    /// buy nothing. A refusal that is a *choice*, not a gap — and the reason
    /// this variant exists rather than being folded into a missing premise.
    ProvenButNothingWouldUseIt,

    // ── the unroll family ─────────────────────────────────────────────────
    /// A short constant range wraps an inner loop that is not proven small, so
    /// copying the outer body copies the inner iterations too and hides nothing.
    InnerLoopNotProvenSmall,
    /// The proven trip count is below the floor under which a vector body plus
    /// its epilogue cannot repay itself.
    TripCountBelowVectorFloor,
    /// The body writes through a strided scatter, which a vector store only
    /// makes slower.
    StridedScatterAccess,

    // ── the vectorisation family ──────────────────────────────────────────
    /// The loop is not one of the two shapes the rewrite recognises: not a
    /// `for i of lo..hi`, a destructuring pattern, a bound that is neither a
    /// literal nor a local nor a parameter, a body that is not a single
    /// `d[i] = …`, or a right-hand side that is not a rebuild from same-index
    /// loads, splats and `+ - * /` over them.
    LoopShapeNotVectorisable,
    /// A vector body's lane loads carry no per-access guard, so the main loop
    /// stands on one precheck — and a precheck bounds the span from **above**
    /// only, which is admissible only when the loop starts at a non-negative
    /// literal.
    LoopStartNotANonNegativeLiteral,
    /// The function has no `LocalId` left to mint, so the vector main loop's
    /// own induction could not be bound and the loop stays scalar.
    LocalIdSpaceExhausted,

    // ── the zero-init family ──────────────────────────────────────────────
    /// The class declares no constructor, so nothing shows a fresh allocation
    /// is written before anything reads one and every one of them is
    /// zero-filled first.
    ClassHasNoConstructor,
    /// A constructor of the class returns with a field it never wrote, so a
    /// fresh allocation is zero-filled before the constructor runs. Every
    /// constructor can run at some site, so one of them suffices.
    ConstructorLeavesAFieldUnwritten,
}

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
                "declare the buffer with `malloc<T>(n)`, or give the receiver an array type"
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
        }
    }
}
