//! [`Reason`] — the rule a fact was proved under.

use serde::{Deserialize, Serialize};

/// The rule that produced a fact.
///
/// Grouped by fact family. A family gains variants as its analysis gains rules;
/// the enum stays flat so a dump line is one token and a reader never has to
/// know which family a reason belongs to in order to read it.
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

    // ── loop unrolling: which rule chose the directive ────────────────────
    /// A source annotation (`@unroll` / `@vectorize`) fixed the directive; no
    /// heuristic was consulted.
    SourceAnnotationDecides,
    /// The loop is the main loop `auto_vectorize` emitted: one vector op per
    /// iteration, so the iteration chain is latency-bound and interleaving
    /// several iterations hides it.
    VectorMainLoopLatencyBound,
    /// The body is small and call-free and reads through an index the loop does
    /// not walk in step, so overlapping iterations overlaps the cache misses.
    GatherBodyLatencyBound,

    // ── inlining: why a body is folded at its call sites ──────────────────
    /// The source demanded `@inline(always)` and no gate refused it, so the
    /// body is folded into every call site whatever its size.
    AuthoredInlineAlways,
    /// The body measures at or under the threshold unconditional folding judges
    /// by, so every call site takes it.
    BodyWithinUnconditionalInlineThreshold,
    /// The source demanded `@inline(always)`, but a gate refused the fold — a
    /// call cycle, an arena body — so only the hint is left to give.
    AuthoredInlineAlwaysFoldRefused,
    /// The body measures within the unconditional threshold, but a gate keeps
    /// it out of that tier — a call cycle, or a fold the growth budget
    /// withdrew — so it is hinted only.
    BodyWithinAlwaysThresholdHeldToHint,
    /// The expanded body fits the hint threshold, so the backend is told the
    /// call likely repays being inlined.
    BodyWithinHintThreshold,

    /// A `??` over a recognised bounded read was opened into the callee's own
    /// fault guard — `!<guard> ? <element> : d`. It proves nothing about the
    /// index: the accessor's guard decides, at the call site, what the nullable
    /// box would have, so this reason names the opening rather than a bound.
    ///
    /// Appended rather than placed beside the other bounds reasons: `Reason`
    /// reaches the stdlib metadata blob, which bincode writes by variant index,
    /// so a tag inserted above would renumber every reason after it.
    AccessorReadOpened,

    /// A constant-count buffer of plain scalars is reachable only through its one
    /// binding, which the body indexes and measures but never re-binds or hands
    /// on, so the frame holds it and no release is owed.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    FrameConfinedBuffer,

    /// An alias of a `Shared<T>` binding declared earlier is read once, as a
    /// projection receiver, and its source is never re-pointed nor read from a
    /// position that hands its reference on: the source's count covers the
    /// alias's whole life, so the alias's own inc/dec pair cancels.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    AliasHeldBySource,

    /// The author signed for the bound under `unsafe` (`getUnchecked` /
    /// `setUnchecked`, a raw pointer offset): no guard, and nothing proven.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    AuthorWaived,

    /// The compiler built the access itself, over an index it chose inside the
    /// buffer it chose: a binding's own slot, a prefetch of a guarded access.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    SynthesisedInBounds,

    /// The value leaves the block that allocates it but never its frame, so
    /// the frame's arena rewind is the last thing that can reach it.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    ScopeEscapeOnly,

    /// The operands' proven intervals combine to a result inside the window of the
    /// operation's type, so the exact result cannot leave it.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    OperandsFitTheWindow,

    /// The compiler built the operation itself, over a counter bounded by a trip
    /// count or a buffer length it chose, so the exact result is in range by
    /// construction.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    SynthesisedInRange,

    /// The body holds a vector of 256 bits or more and loops or runs enough
    /// statements per call to repay the call into its copy for a wider CPU level.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    CopyRepaysItsCall,

    /// The body holds an exact `fma`, a call into a CPU-selected kernel at the
    /// build's level and one instruction in the copy.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    CopyExecutesFusedMultiplyAdd,

    /// Loops the vectoriser rewrites on float lanes at the copy's level make up
    /// most of the body.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    CopyHoldsFloatLoops,

    /// A copied function hands this one a wide vector, so the call stays
    /// within one level only if this one is copied too.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    CopyCalledWithAWideVector,

    /// The body holds a vector of 512 bits or more, one register at the
    /// `x86-64-v4` level where a v3 body uses two.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    CopyHoldsAvx512Vectors,

    /// A loop of the body calls a copied function once per iteration, so the
    /// body is entered once, and its copy calls the callee's copy, where the
    /// call can be inlined.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    CopyCallsACopyInALoop,

    /// A hot loop moved into a function of its own, which alone is entered by
    /// a switch on the host's level.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    HotLoopLeftForACopy,

    /// The dividend's proven interval lies inside the window on which
    /// `(x & M) + (x >> k)` and one conditional subtract equal `x % M`, for a
    /// divisor `M = 2^k - 1`.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    DividendInsideMersenneWindow,

    /// The allocation replaces a buffer whose live prefix is copied across and
    /// which is then released, so one `realloc` carries the prefix and the copy
    /// and the release are deleted.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    GrowCopyFoldedIntoRealloc,

    /// `range` proved a finite upper bound for an allocation's element count,
    /// so the size-overflow trap is decided against that ceiling.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    CountBoundedAbove,

    /// The body reads no memory and writes none: every statement and expression
    /// is arithmetic over values, or a call to a function already proven so.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    BodyTouchesNoMemory,

    /// The body reads memory and writes none, every read reached through the
    /// function's own pointer parameters.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    BodyReadsOnlyThroughParameters,

    /// The body reads memory and writes none, but at least one read is rooted
    /// outside the parameters (a local pointer, a global, a callee's reads).
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    BodyReadsOtherMemory,

    /// A libm symbol whose only effect is one the language cannot observe: a pure
    /// operation, or a write to `errno`.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    NativeLibmHasNoMemoryEffect,

    /// No statement or expression of the body frees, and every function it can
    /// reach is itself proven to free nothing.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    NoPathFrees,

    /// Every path of the body leaves by `throw`, so it never returns normally.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    EveryPathThrows,

    /// The arm leaves by `throw`, or by an unconditional call to a function that
    /// always throws, on every path.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    ArmAlwaysLeavesByThrow,

    /// The `if` is the function's leading fault guard, whose then-arm is the
    /// fault path whatever it returns.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    LeadingFaultGuardArm,

    /// Every argument of the returned call is a by-value scalar, so no pointer
    /// into this frame can be read by the callee after the frame is released.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    ReturnedCallTakesOnlyScalars,

    /// The `if` assigns only cheap scalars and its condition orders two loaded
    /// values, so the data decides the choice and no predictor can learn it.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    ChoiceFollowsLoadedData,

    /// The loaded value is an owning or borrowing pointer wrapper, which the
    /// ownership rules keep non-null once its object is constructed.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    OwnedPointerLoadIsNonNull,

    /// The binding's type is a pointer wrapper and its nullability was proven
    /// non-null, so a zeroed slot's null cannot reach a load of it.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    BindingProvenNonNull,

    /// Every caller of the function is a direct call this program compiles, so
    /// the declaration and each call site can agree on a private convention.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    EveryCallerIsADirectCall,

    /// The body bumps arena storage and none of it reaches a place that outlives
    /// one iteration, so each turn of the loop may rewind to its entry mark.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    ArenaStorageConfinedToIteration,

    /// The compiler demanded the fold of a copy it made, and no gate refused
    /// it, so the body is folded into every call site whatever its size.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    DemandedInlineAlways,

    /// The compiler demanded the fold of a copy it made, but a gate refused it
    /// — a call cycle, an arena body — so only the hint is left to give.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    DemandedInlineFoldRefused,

    /// A build with no fused multiply-add of its own gave every function one
    /// rounding per operation, so a CPU-level copy that has the unit answers the
    /// bits the build does.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    FusionForbiddenForTheCopies,

    /// The argument is the caller's own read-only parameter, whose storage is
    /// already a copy made for the caller's call that nothing writes, so the
    /// callee reads that storage and no second copy is made.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    ArgumentForwardedWithoutCopy,

    /// Every argument of the returned call is a by-value scalar or the caller's
    /// own read-only parameter passed on as the storage it was given, so none
    /// points into this frame and the call may carry `tail`.
    ///
    /// Appended, not placed by family: the metadata blob tags reasons by index.
    ReturnedCallTakesNothingFromThisFrame,
}
