//! Why a pass **refused** — the mirror of [`Reason`](axle_hir_core::stamp::Reason).
//!
//! `Reason` answers "under which rule does this fact hold". Nothing answered
//! "which rule did this site fail".
//!
//! The two are not the same enumeration and must not be one: putting a `Reason`
//! on a fact nobody proved would read as a proof, and `Reason::Conservative` —
//! the only value available for an unproven fact — cannot distinguish *examined
//! and refused* from *never examined*. That collapse is what makes "why didn't
//! this optimise?" a source-reading exercise instead of a query.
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
/// [`Reason`]: axle_hir_core::stamp::Reason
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
    /// builder refuses, a machine frame, a carried generic body, or a lambda
    /// body — so its calls are missing from the list an entry fact rests on.
    CallerNotRecorded,

    /// The program's call graph could not be built, so no call edge is trusted
    /// and every function keeps the answer an unanalysed one carries.
    CallGraphNotBuilt,
    // ── the inlining family ───────────────────────────────────────────────
    /// The body, once every unconditionally-inlined callee is folded in,
    /// exceeds the threshold.
    BodyTooLarge,
    /// The body is opaque to this analysis — a native shim has none, and a
    /// machine takes its frame as its one parameter.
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
    /// The callee computes floats under another `@float` mode than its caller,
    /// and an opened body is emitted under the caller's.
    FloatModesDiffer,

    // ── the allocation family ─────────────────────────────────────────────
    /// The value outlives the frame, so no stack or arena tier can hold it.
    EscapesFrame,
    /// The frame owns the value and reads it after a frame slot would have been
    /// reused, or tears it down at an overwrite.
    OutlivesItsSlot,
    /// The value shares a name or a choice with an object made elsewhere: a
    /// callee's, which is on the heap, or one that already had an owner.
    SharesAHeapSlot,
    /// The closure captures a counted handle whose count is given back before the
    /// frame ends, so its environment takes a count of its own.
    CapturedHandleEndsEarlier,
    /// A choice yields an object this frame made on one branch and somebody
    /// else's on another, so no one release serves both.
    ChoiceMixesOwners,
    /// Something else may hold what a slot of the array holds, so the array
    /// releases none of its slots.
    SlotMayHaveAnotherOwner,
    /// A store on some paths only gives the name storage of another owner, and
    /// the name leaves or is copied where no flag can follow it.
    LoanNoFlagFollows,
    /// Another name, a parameter's holder or a capture may hold the environment
    /// of the function value too.
    EnvironmentHeldElsewhere,
    /// An exit hands out a part of a counted object, and the part has no count of
    /// its own: the handle is kept, and nobody gives its count back.
    HandedOutPartHasNoCount,
    /// The byte size is not known at compile time, so no fixed-size tier
    /// applies.
    SizeNotStatic,
    /// A stdlib handle class has no struct to place anywhere: its value is a
    /// box address an FFI call hands back, so no tier applies to it.
    HandleClassHasNoStorage,
    /// The class's teardown does something and no destructor is named for it,
    /// so a rewind of the arena would reclaim the storage without running it.
    TeardownHasNoDestructor,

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

    // ── the parameter-passing family ──────────────────────────────────────
    /// A caller reaches this body by a route that knows a signature of types and
    /// nothing of the body — a function value, a trait slot, a `spawn`, a
    /// constructor, a foreign caller — so a convention that rests on what the
    /// body does cannot be agreed with it.
    SignatureSharedWithIndirectCallers,
    /// The function calls itself, and its tail-call rewrite owns the by-value
    /// shape of every parameter.
    FunctionCallsItself,
    /// The body writes the struct, or a part of it: a field store, an element
    /// store, an array fill, a whole-value assignment.
    ParameterWrittenInBody,
    /// The body takes the address of the struct or of a part of it — to lend it
    /// to a callee that writes, or to keep — so a write can reach it unseen.
    ParameterAddressTaken,
    /// A closure captures the parameter.
    ParameterCapturedByClosure,
    /// The struct is narrow enough for the argument registers, which hold it
    /// cheaper than a store and a reload through memory.
    StructFitsInArgumentRegisters,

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
    /// A comparison, or a `bool` bound to one, is read as a number — stored,
    /// computed with, returned or reassigned. A mask has no lane value: only a
    /// condition reads it.
    MaskReadAsValue,
    /// A conditional arm, or the right clause of `&&` / `||`, loads from a place
    /// the iteration would not otherwise read, so computing it on every lane
    /// could touch memory the scalar loop never does.
    ClauseReadsPlaceNothingElseReads,
    /// A `bool` the body reads is not the mask of a test: it is reassigned,
    /// bound to something no comparison computes, or a parameter or a local the
    /// loop never writes, so no mask names it.
    FlagNotATest,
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

    // ── the object-sharing family ─────────────────────────────────────────
    /// A store into an owning place reads an object out of another owning
    /// place, or out of a call that is not proven to hand it over, so the
    /// object has a second holder and its class must be counted.
    StoreNotProvenUnique,
    /// The class's layout is fixed outside this compilation unit, so it cannot
    /// carry a count.
    ClassLayoutIsFrozen,
    /// The class is held through a `Trait` slot, whose release is the
    /// owned tag dispatch and has no counted form.
    TraitObjectHasNoCountedRelease,

    // ── the refcount-convention family ───────────────────────────────
    /// The callee lets the parameter's reference escape its frame — through a
    /// `return`, a store, a forwarded call, a `spawn`, a closure capture or an
    /// address-of — so the callee must hold a share of its own, and the caller's
    /// reference cannot cover the call. The `detail` names the channel.
    ParameterRetainsReference,
    /// An argument at some call site is not a stable place the caller keeps
    /// across the call: a fresh allocation or a call result may be the caller's
    /// only reference, handed in expecting the callee to release it. The
    /// `detail` names the place kind and the call.
    ArgumentNotStable,
    /// No call the pass can read passes the parameter's slot: the callee has no
    /// direct caller, or is a method, constructor or trait slot — whose callers
    /// the pass does not pair with parameters — so an unseen caller may hand in
    /// its only reference.
    NoObservedCallSite,

    // ── the alias-pair family ────────────────────────────────────────
    /// The alias is read more than once, so some read other than the single
    /// projection the elision is proven for may hand its reference on.
    AliasReadMoreThanOnce,
    /// The alias is never read, or its one read is not the receiver of a
    /// projection (`a.f`, `a[i]`, `*a`), the only read that hands nothing on.
    AliasNotReadAsProjectionReceiver,
    /// The alias is assigned after its declaration, and a store releases the
    /// reference the elided increment never raised.
    AliasRepointed,
    /// The binding the alias was read from is assigned, so its count no longer
    /// covers the alias for the alias's whole life.
    AliasSourceRepointed,
    /// The binding the alias was read from is read from a position that hands
    /// its reference on — a call argument, a transition, a `return`, a `spawn`.
    AliasSourceReadByConsumer,

    // ── the remainder-fold family ─────────────────────────────────────────
    /// The dividend, the operands' unified type and the result are not one
    /// integer type, so the fold's masks and shifts, written in the result's
    /// type, would not read the dividend's bits.
    OperandTypesDiffer,
    /// The divisor literal is not `2^k - 1` with `k >= 2`, the only shape for
    /// which `x == (x >> k) + (x & M) (mod M)` holds and a reduction exists.
    DivisorNotMersenne,
    /// The divisor is `2^k - 1`, but `k` is not strictly below the width of the
    /// integer type, so the shift that isolates the high part is not defined.
    DivisorShiftOutsideWidth,
    /// No interval was proven for the dividend, so nothing says it is
    /// non-negative or small enough for one conditional subtract.
    DividendRangeNotProven,
    /// The dividend's proven interval is not wholly inside `[0, 2^(2k) - 2]`
    /// with an intermediate sum the type holds, the window on which one
    /// conditional subtract finishes the reduction.
    DividendOutsideExactWindow,
    /// The fold reads the dividend four times, so it must be a small tree of
    /// effect-free integer operations; this one holds a call, a memory read, a
    /// division or remainder, a variable shift count, or too many nodes.
    DividendNotCheapToRepeat,

    // ── the buffer-growth family ──────────────────────────────────────────
    /// The block allocates an array and releases one, but in neither order of
    /// the grow the rewrite recognises: the old buffer bound from the place
    /// before the allocation overwrites it, or the replacement bound to a local
    /// and stored into the place after the copy and the release.
    NoRecognisedGrowShape,
    /// The release tears down each element, and `realloc` moves elements into
    /// the new block instead of destroying them, so a buffer of owning elements
    /// cannot be grown by it.
    ReleaseCarriesElementCleanup,
    /// The allocation is not one `realloc` can take over: another tier's
    /// deallocator pairs with it, it is zero-filled over elements that own
    /// something, or an earlier rewrite already stamped it.
    AllocationTierCannotRealloc,
    /// No statement between the allocation and the release copies the old buffer
    /// into the new one as a leading prefix: a bulk copy of `0..n`, or a counted
    /// loop whose body is only `new[i] = old[i]` with a unit step.
    CopyNotALeadingPrefix,
    /// The copy loop's counter is not set to the literal `0` by the last
    /// statement that names it, so the loop may copy a slice and leave leading
    /// slots as the allocator returned them.
    CopyCounterNotProvenZero,
    /// The allocation of the replacement is not reached from the copy through
    /// plain bindings, so a statement between them can read the old buffer,
    /// call something that does, or leave the block.
    ReplacementAllocationNotAdjacent,
    /// The copy keeps a bounds guard that would move in front of the `realloc`,
    /// and its count is not a literal, nor a signed place that no statement
    /// between the allocation and the copy can write.
    CheckedCountMovesBeforeTheAllocation,
    /// Another statement of the block, or its tail, names the old buffer or its
    /// snapshot, which after the `realloc` is memory the allocator may have
    /// moved.
    OldBufferStillNamed,

    // ── the array-count family ────────────────────────────────────────────
    /// `range` recorded no interval for the count, or recorded the empty one,
    /// which says nothing about a value.
    CountRangeNotProven,
    /// The count's interval reaches below zero, so a negative count may reach
    /// the unsigned size product.
    CountMayBeNegative,
    /// The count's interval has no finite upper end that fits an unsigned size,
    /// so no ceiling discharges the size-overflow trap.
    CountNotBoundedAbove,

    // ── the effects family: what a body does to memory ────────────────────
    /// The body holds a loop, or a `break` / `continue` that only a loop can
    /// hold, and a loop may never end.
    BodyHoldsLoop,
    /// The body holds a `throw`, a `try` or a `defer`, so it may leave by an
    /// unwind.
    BodyMayUnwind,
    /// The body holds a statement or expression that releases storage: a free, a
    /// destructor, a teardown or a refcount release.
    BodyReleasesStorage,
    /// The body holds a `synchronized` region.
    BodySynchronizes,
    /// The body holds a nested block, a nested item or a base-constructor call
    /// the walk cannot tell from one that owns scope state.
    BodyHoldsOpaqueStatement,
    /// The body assigns, increments, or fills or copies array elements.
    BodyWritesMemory,
    /// A call in the body names no callee with a usable summary: it is not a
    /// direct call, the callee is not classified yet, or the callee writes.
    CalleeHasNoSummary,
    /// An expression of the body is neither an arithmetic leaf, a read through a
    /// place, nor a call to a summarised function.
    ExpressionNotEffectFree,
    /// A `match` pattern compares a string or a constant, or projects out of the
    /// scrutinee, which reads memory.
    PatternReadsMemory,
    /// The declaration is foreign, so it has no body to classify, and its symbol
    /// is not one whose effect is known.
    NativeNotWhitelisted,

    // ── the free family ───────────────────────────────────────────────────
    /// The function resets an arena at every exit, which releases the arena's
    /// blocks.
    BodyResetsArena,
    /// The body spawns, awaits or creates a coroutine, running code the walk
    /// cannot see into.
    BodyRunsOpaqueCode,
    /// A call site of the body resolves to no callee: a trait slot, a function
    /// value or an import.
    CalleeTargetUnresolved,
    /// A function the body calls may free, directly or through its own callees.
    CalleeMayFree,

    // ── the cold family ───────────────────────────────────────────────────
    /// The function throws on one path and returns or falls through on another.
    SomePathLeavesNormally,
    /// Both arms of the `if` leave by `throw`, so a weight favours neither side.
    BothArmsLeaveColdly,

    // ── the returned-call family ──────────────────────────────────────────
    /// An argument of the returned call is not a by-value scalar, so it may
    /// point into this function's frame, which is released before the callee
    /// reads it.
    ArgumentNotByValueScalar,
    /// The returned call may raise, and the check that follows it runs in this
    /// function's frame.
    ReturnedCallMayRaise,

    // ── the loop-invariant divisor family ─────────────────────────────────
    /// The quotient is truncated to a narrower integer, the array-index idiom
    /// whose non-negativity guard the magic-multiply sequence would break.
    QuotientTruncatedToIndex,

    // ── the branch-hint family ────────────────────────────────────────────
    /// The `if` is a select-shaped diamond, but it sits outside every loop, so
    /// its branch runs once per call and no hint repays itself.
    BranchOutsideAnyLoop,
    /// The condition is not an ordering comparison of two memory reads, so
    /// nothing says the data decides the choice.
    ConditionNotTwoLoadedValues,
    /// The condition reads a local the arms assign, a loop-carried chain whose
    /// branch is almost always one way.
    ConditionFedByItsOwnResult,

    // ── the parameter-claim family ────────────────────────────────────────
    /// The parameter is `mut`: it addresses the caller's own value, which the
    /// body may write whole or hand to a writer the walk does not see.
    ParameterPassedMutable,
    /// The body reads through the parameter, or writes deeper than a direct
    /// store, which loads an intermediate pointer.
    ParameterReadInBody,
    /// A dynamic array's bounds guard loads its length header through the
    /// pointer, a read the HIR does not show.
    DynamicArrayLengthHeaderIsRead,
    /// The parameter is an array, a function value, a future or a raw pointer,
    /// whose capture semantics the attribute would misstate.
    ParameterTypeHasNoCaptureGuarantee,

    // ── the load-assumption family ────────────────────────────────────────
    /// The loaded slot is declared nullable, so a `!nonnull` would let the
    /// optimiser delete the test that reads its null.
    LoadedPointerMayBeNull,
    /// The load is the read a teardown or a refcount operation makes of the slot
    /// as it is, zero included, so no non-null guarantee holds there.
    LoadReadsTheRawSlot,
    /// No proof says the binding is non-null, so a zeroed slot's null may still
    /// reach a load of it.
    BindingNullabilityNotProven,

    // ── the calling-convention family ─────────────────────────────────────
    /// A caller or a definition outside this program's call lowerer — a C
    /// export, the entry point the C runtime calls, a native symbol — agrees
    /// only on the C convention.
    CalledFromOutsideTheProgram,
    /// Something holds the function's address — a dispatch row, a spawn target,
    /// a function value — and a call through it uses the C convention.
    FunctionAddressTaken,
    /// The function is a constructor, destructor or method, also called through
    /// paths outside the call lowerer: `new`, `super(…)`, a scope-exit
    /// destructor, the dispatch switch.
    CalledThroughOtherLowerers,

    // ── the iteration-scope family ────────────────────────────────────────
    /// An arena value of the loop body reaches a place that outlives one
    /// iteration, so a rewind at the iteration's end would recycle it under its
    /// holder. The `detail` names the route.
    ArenaValueOutlivesIteration,

    // ── the frame-placement family ────────────────────────────────────────
    /// An element of the buffer owns something, and neither the frame's pop nor
    /// the arena's rewind walks the slots, so the element would never be
    /// released there.
    ElementsOwnResources,
    /// A `realloc` grows the buffer's block, and `realloc` knows no arena
    /// chunk, so the block stays on the heap.
    BufferGrownByRealloc,
    /// The buffer is stored into a dynamic `T[]` slot, which must survive the
    /// frame that built it, so no frame placement applies.
    BufferStoredInDynamicSlot,
    /// A frame that waits parks in a call declared `@wait(parks)` that has no
    /// suspend form, so it keeps a stack of its own.
    ParksWithoutASuspendForm,
    /// A frame waits where a state machine cannot resume: under a scope whose
    /// cleanup would replay, or at a monitor's entry.
    WaitWhereAMachineCannotResume,
    /// A frame that waits reaches a call through a function value or into an
    /// imported body, which may wait in a way no machine form covers.
    ReachesAnUnnameableCall,
    /// A frame calls a body that keeps a stack of its own while it waits.
    CallsABodyThatNeedsAStack,
    /// A frame reaches a wait through a call no `await` can stand in for: a
    /// method, a trait slot, a constructor or a teardown.
    WaitsThroughAnUnawaitableCall,
    /// The function has no body this build may copy: a native, a template, a
    /// body the standard library carries, one bound to another symbol, or the
    /// program's entry point.
    NoBodyToCopy,
    /// A release in the body may run a destructor that waits, at a point the
    /// deciding pass runs too early to see.
    ReleaseMayWait,
    /// The body holds storage its scopes give back, and a machine leaves its
    /// scopes at every wait: an arena allocation, or a captured environment.
    HoldsScopedStorageAcrossAWait,

    // ── the unreleased-storage family ─────────────────────────────────────
    /// The constructor stores its receiver somewhere else, so the block it
    /// abandons by raising may still be held.
    ConstructorParksReceiver,
    /// The constructor's body could not be read, so nothing proves the block
    /// it abandons is free to release.
    ConstructorUnread,
    /// The value sits in a trait-typed slot whose declarers are open.
    TraitSlotIsOpen,
    /// No escape verdict reached the allocation, so nothing proves who owns
    /// it.
    NoEscapeVerdict,
    /// A native routine owns the storage.
    NativeOwnsStorage,
    /// A handle is dropped without its closing call.
    HandleNeverClosed,
    /// A second holder may name the value a store displaces.
    DisplacedValueShared,
    /// The store has no place for the release of the value it displaces.
    DisplacedStoreUnplaced,
    /// A raising constructor writes the field outside the statement list of
    /// its own body.
    FieldWrittenOffSpine,
    /// The reclaim proved no sole owner of the value a store displaces.
    DisplacedOwnerUnproven,
    /// The value is written into a name under a branch or a loop.
    StoredOffDeclaringBlock,
    /// An array buffer built where it is read, which no name holds.
    TemporaryHasNoName,
    /// The field's holder has no destructor to release its last value.
    HolderHasNoDestructor,
    /// A task borrows the value and nothing proves the frame waits for it
    /// before its exit.
    LentToAnUnjoinedTask,
    /// Something else holds a part of the value, which releasing it would free.
    PartHeldElsewhere,
    /// No single rule claims the release of an allocation, which is refused
    /// as an internal error.
    NoSingleReleaser,
    /// A field is owed a release and the walk filed none.
    FieldReleaseNotFiled,
    /// A name bound or moved on each turn of a loop may read what another
    /// owner shares.
    LoanSharedAcrossTurns,
    /// A name reads a value whose owner is declared in a block that ends
    /// first.
    LoanOwnerEndsFirst,
    /// The turns of a loop may leave an owner on another's storage, and no
    /// snapshot can hold the two apart.
    LoanTurnsNotHeldApart,
    /// Nothing states how the body obtained the storage, so it may not release
    /// it.
    StorageOriginUnstated,
    /// A store passes a release to the name it stores into, and that name may
    /// not file it.
    PassedReleaseRefused,
    /// A field store offers the value it displaces to the names that read it,
    /// and none can release it.
    NoReaderTookTheValue,
    /// A value that leaves on some paths only gets no drop flag, so no path
    /// releases it by one. The `detail` names the clause.
    DropFlagRefused,
    /// A path of the function returns a value no walk tells apart from what it
    /// was handed, so a caller may not release the result as its own.
    ResultMayNameAnInput,
    /// The finished body makes a value and no path of it gives the value back.
    NeverReleased,
    /// The finished body releases a value every path had released before.
    ReleasedTwice,
    /// The finished body holds control flow its releases cannot be read back
    /// through, so nothing is known of them.
    BodyNotFollowed,
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::Blocker;

    /// A journal keeps one entry per refusal kind: a refusal recorded twice is
    /// one line, and two different missing premises stay two lines.
    #[test]
    fn test_blocker_journal_set_keeps_one_entry_per_refusal_kind() {
        let recorded = [
            Blocker::ObligationNeverPosed,
            Blocker::NoUpperRelation,
            Blocker::ObligationNeverPosed,
            Blocker::NoConvergence,
        ];
        let distinct: HashSet<Blocker> = recorded.into_iter().collect();
        assert_eq!(distinct.len(), 3);
    }

    /// A pass gated out of the pipeline and a pass that ran and changed nothing
    /// answer the schedule's question differently, so they never share a variant.
    #[test]
    fn test_blocker_gated_out_pass_is_not_nothing_to_do() {
        assert_ne!(Blocker::PassGatedOut, Blocker::NothingToDo);
    }
}
