//! Layer: L1 — Data / core — types and traits, no side effects.
//! Depends on: axle_common (L1), axle_interval (L0).
//!
//! The vocabulary of the HIR: what a program's nodes are *made of*, and what
//! they carry once sema has decided.
//!
//! Nothing here names an expression, a statement, a function or a program.
//! That is the membership rule, and the compiler holds it: `axle_hir`, which
//! owns the tree, depends on this crate and not the reverse. A method that
//! needs a node is written beside the node.
//!
//! # Module layout
//!
//! - [`ids`] — one newtype per domain ([`TypeId`], [`FunctionId`], [`LocalId`],
//!   [`HirNodeId`], …).
//! - `ops` — the operator enums, one per family ([`ArithOp`], [`CmpOp`],
//!   [`LogicOp`], [`BitOp`], [`UnaryOp`], [`CastKind`]); `cast_between` picks
//!   the cast a pair of types converts through.
//! - [`ty`] — [`HirType`] and what is asked of a type alone: peeling,
//!   classification, layout, storage tier.
//! - [`verdict`] — the total enums a node carries for a decision sema makes and
//!   codegen transcribes, each with a documented conservative `Default`.
//! - `stamp` — [`Stamped`]: a fact with the pass and the rule that proved it.
//! - [`decision`] — the decision journal: what each pass concluded and what it
//!   refused, queried by subject.
//! - [`tables`] — static lookup tables: builtins, primitive methods, intrinsic
//!   lowerings, atomics, vector math.
//! - [`naming`] — name conventions shared across the sema / codegen boundary.

mod cast_between;
pub mod decision;
pub mod ids;
pub mod naming;
mod ops;
mod stamp;
pub mod tables;
pub mod ty;
mod vector;
pub mod verdict;

pub use ids::{
    ArenaId, BuiltinId, CleanupSetId, CrateId, FunctionId, GlobalId, HirNodeId, ImportId, LambdaId,
    LocalId, MethodId, ParamId, StringId, TypeId,
};
pub use naming::Visibility;
pub use ops::{ArithOp, BitOp, CastKind, CmpOp, CompoundOp, IncDecOp, LogicOp, UnaryOp};
pub use stamp::{PassId, Reason, Stamped};
pub use tables::atomics::{AtomicCell, AtomicLowering, AtomicOperation, AtomicOrdering};
pub use tables::intrinsics::IntrinsicLowering;
pub use tables::vector_math::{VectorLane, VectorMath};
pub use tables::{
    builtin_properties, builtins, integer_intents, intrinsics, primitive_methods, vector_math,
};
pub use ty::{
    nullable, AliasClass, ArraySize, BoundedWindow, Conversion, EnumPayloadDrop, FnAbi,
    FunctionSig, HirType, LayoutRepr, PrintRendering, ProvenAlign, RecordPacking, ScalarSignedness,
    SlotWindow, TupleLabels, TupleShape,
};
pub use vector::{VectorElem, VectorOp, VectorShape};
pub use verdict::{
    AbandonedBlockRelease, AccessBytes, AllocEscape, AllocationShape, AnnouncedRange, ArithFit,
    ArithOverflow, ArrayBulkMode, ArrayCountCheck, ArrayCountProof, ArrayElementCleanup,
    ArrayRelease, AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop, BodyKeep, BoundsCheckPolicy,
    BranchPredictability, BufferElementCount, BulkBounds, CallConvention, CallReturn, CalleeWrites,
    CallerBuffers, CallerElements, ClassOrigin, ClassSharing, ColdArm, ContainerMove, CopyBounds,
    CountCeiling, CountSource, CtorDisposition, DivFacts, DivGuard, DtorOrigin, ElementOwnership,
    ErrorMask, ErrorRanks, FailureRecord, FieldReceiverStorage, FieldSlot, Finalization, FpMode,
    FrameConfinement, FunctionAddress, HandedRelease, Heat, HirAllocStrategy, HirFunctionKind,
    HirLenSource, HirPrecheckWindow, HirTripCount, IndexSignedness, InlineHint, InlineRequest,
    IntExtremum, LastDrop, LaunchJoins, LoadAbiAttrs, LocalRole, LoopUnrollDirective, MapUpsertOps,
    MemoryEffect, MonitorExclusion, NarrowingFit, OverflowSafety, ParamAbiAttrs, ParamPassing,
    ParamRcConvention, PlainOverflow, PointerNullability, ProvenRange, PurityInfo, RangeSignedness,
    Reach, RefcountAtomicity, Rethrow, ReturnPointerClaim, RttiLayout, SelfAbiKind, SharingSite,
    SharingWitness, SharingWitnessKind, SlotClass, SlotOwnership, SpawnResult, SpawnRuntime,
    StoreShape, SuspensionKind, TailPosition, TerminationInfo, TraitReleaseBody, UpsertRole, Wait,
};
