//! Verdicts — proven facts, spelled as total enums the HIR node carries.
//!
//! # Pipeline role
//!
//! Every type here names one decision an `axle_sema` pass makes and
//! `axle_codegen` transcribes (CONV-001). They live in `axle_hir_core` because the
//! HIR is the contract between the two: a classification written on the codegen
//! side is a fact codegen derived, and a classification written on the sema side
//! with no carrier is a fact that has to travel in a side table.
//!
//! # Carried, not derived
//!
//! The name is the distinction. A **verdict** rides on the node it is about: a
//! consumer holding the node holds the answer, and the two cannot come apart.
//! A fact `axle_sema_facts` supplies is **derived** — computed by walking the
//! program, keyed by nothing, valid for the program it was built from. The two
//! fail differently, so they are not the same word: a stale verdict is
//! impossible, while a derived fact re-read after a rewrite is exactly the
//! hazard the pass schedule's invalidation domain exists to name.
//!
//! # Why an enum rather than a set of booleans or a side table
//!
//! Two failure shapes motivate the shape of this module.
//!
//! A **side table keyed by [`crate::HirNodeId`]** does not travel with a cloned
//! subtree. `inline_trivial` splices a callee body into a call site, generic
//! instantiation clones a template body per instance, and both renumber the
//! nodes they copy: the clone gets fresh ids the table has no entry for (the
//! fact is lost) while the old id may be reissued to an unrelated node (the fact
//! is transplanted onto it). A field is copied with the node, so neither can
//! happen.
//!
//! **Several orthogonal booleans** make contradictory states representable. Four
//! independent flags describing one buffer admit sixteen combinations of which
//! only five mean anything, and nothing rejects the other eleven. An enum admits
//! exactly the states that exist, and a consumer's `match` over it is total — so
//! adding a state breaks the consumers at compile time instead of falling into
//! their `_ =>` arm.
//!
//! # Folders
//!
//! A folder names what its verdicts are about, never the pass that writes them.
//!
//! | folder | its verdicts answer |
//! |---|---|
//! | `abi/` | what a signature may state about the values that cross it, and how a parameter receives its argument |
//! | `access/` | what an indexed access must check, how its index is widened, and where its length is read |
//! | `arithmetic/` | what an integer operation may assume and owes on overflow |
//! | `class/` | what a class is, how it is laid out and constructed |
//! | `control/` | what a control construct can be observed to do, and what is proved of a loop's iterations |
//! | `effects/` | what a call may do to memory its caller sees |
//! | `function/` | whether a build can run a function, and the contracts stated for every call of it |
//! | `memory/` | what an allocation or a refcounted object is owed, what a call's inputs flow into (what a function keeps of one, which one its result names), and who releases what a constructor abandons |
//!
//! # Defaults
//!
//! Every type whose absence must be survivable carries an explicit, documented
//! `Default`, and that default is always the **conservative** answer: the one
//! that keeps a guard, keeps a header, keeps an atomic operation, assumes a
//! fault can happen. An analysis that has not run therefore costs an
//! optimisation, never a correctness property. Each `Default` names, in its own
//! doc, the failure it protects against.

mod abi;
mod access;
mod arithmetic;
mod class;
mod control;
mod effects;
mod function;
mod memory;

pub use abi::{
    ParamAbiAttrs, ParamPassing, ParamRcConvention, PointerNullability, ReadOnlyArgSource,
    ReturnPointerClaim, SelfAbiKind, SlotClass,
};
pub use access::{
    AccessBytes, ArrayBulkMode, BoundsCheckPolicy, BulkBounds, CopyBounds, FieldReceiverStorage,
    HirLenSource, HirPrecheckWindow, IndexSignedness, LoadAbiAttrs,
};
pub use arithmetic::{
    AnnouncedRange, ArithFit, ArithOverflow, DivFacts, DivGuard, IntExtremum, NarrowingFit,
    OverflowSafety, PlainOverflow, ProvenRange, RangeSignedness,
};
pub use class::{
    ClassOrigin, CtorDisposition, DtorOrigin, Finalization, MapUpsertOps, RttiLayout, UpsertRole,
};
pub use control::{
    BranchPredictability, ColdArm, DiscardedRelease, FrameForm, HirTripCount, LaunchJoins,
    LentArguments, LoopUnrollDirective, MachineForm, MonitorExclusion, ProtectedScope, Rethrow,
    ShapeBlocker, SpawnResult, SpawnRuntime, StackReason, SuspensionKind, UnawaitableCall,
};
pub use effects::{
    BufferElementCount, CallReturn, CalleeWrites, CallerBuffers, ErrorMask, ErrorRanks, FieldSlot,
    MemoryEffect, PurityInfo, TailPosition, TerminationInfo,
};
pub use function::{
    CallConvention, FailureRecord, FpMode, FunctionAddress, Heat, HirFunctionKind, InlineHint,
    InlineRequest, LocalRole, Reach, Wait,
};
pub use memory::{
    AbandonedBlockRelease, AllocEscape, AllocationShape, ArrayCountCheck, ArrayCountProof,
    ArrayElementCleanup, ArrayRelease, BodyKeep, CallerElements, ClassSharing, ContainerMove,
    CountCeiling, CountSource, DepartureKind, ElementOwnership, FillElision, FrameArrayDrop,
    FrameConfinement, FrameFieldDrop, HandedRelease, HirAllocStrategy, InlineSlots, KeptAt,
    LastDrop, LeakReason, RefcountAtomicity, ReleaseShape, ResultAlias, Retention, ReturnedStorage,
    SharingSite, SharingWitness, SharingWitnessKind, SlotClaim, SlotContent, SlotDropKind,
    SlotOwnership, StoreShape, TraitReleaseBody, UnconsumedArray, UnwindOwner, ValueRelease,
};
