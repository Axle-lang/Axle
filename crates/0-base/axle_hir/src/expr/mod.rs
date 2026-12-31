//! `HirExpr` — typed expression nodes produced by sema and consumed
//! by codegen / memory analyses.
//!
//! Every [`HirExpr`] carries:
//! - `id: HirNodeId` — stable identifier, distinct from AST NodeId.
//! - `span: Span` — source location (may be anonymous for synthesised nodes).
//! - `ty: HirType` — **always present**, never `Option`. Sema
//!   guarantees completeness before handing the HIR downstream.
//! - `kind: HirExprKind` — the variant.
//!
//! Notable design choices:
//!
//! - Literals carry their classified type implicitly via `ty`, but the
//!   variant name still names the primitive kind (`IntLiteral(i128)`,
//!   `FloatLiteral(f64)`, …).
//! - Binary operators are split per family (`ArithBinary`, `CmpBinary`,
//!   `LogicBinary`, `BitBinary`, `RangeBinary`). String concatenation
//!   is a first-class variant (`StringConcat`), not an overloaded
//!   `Add`.
//! - Allocation is split by storage (`StackAlloc`, `ArenaAlloc`,
//!   `HeapAlloc`, `SharedAlloc`, `NewArray`). Codegen dispatches on the variant;
//!   it doesn't re-derive the decision.
//! - A call's target is an enum ([`HirCallTarget`]) already resolved by
//!   sema — function / method / builtin / constructor / lambda / import.
//!
//! Layout: the node is `node`, its catalogue `kind`, the structs a variant
//! carries `payloads`. What is asked of an expression is sorted by subject:
//! `calls/` (target, effects, unwinding, closures), `places/` (what a place
//! names and what a write to it changes), `memory/` (allocation and where
//! storage comes from), `values/` (what evaluating it yields and costs).
//! Every name is re-exported here, so a reader writes
//! `axle_hir::expr::HirArithBinary` without naming a folder.

mod calls;
mod kind;
mod memory;
mod node;
mod payloads;
mod places;
mod predicates;
mod project;
mod values;

use calls::{argument_reach, call_effect, call_target, closure, unwind_edge};
use memory::{aggregate_flow, buffer_fill, new_array, realloc, storage_origin};
use places::{buffer_scalar, field_write, place_root, writes};
use values::{effect, null_tests, operand_run, roundtrip};

pub use aggregate_flow::AggregateFlow;
pub use argument_reach::ArgumentReach;
pub use buffer_fill::BufferFill;
pub use buffer_scalar::BufferScalar;
pub use call_effect::CallEffect;
pub use call_target::{HirCallTarget, HirLValue};
pub use closure::{
    Capture, CaptureMode, CaptureSource, ClosureEnvLayout, EnvTier, HirClosure, OwnedEnvField,
};
pub use effect::NodeEffect;
pub use field_write::FieldWrite;
pub use kind::HirExprKind;
pub use new_array::{FramePlacement, FrameRefusal};
pub use node::HirExpr;
pub use null_tests::{ConditionOutcome, Nullness};
pub use operand_run::OperandRun;
pub use payloads::{
    ArgHandover, HirAllocation, HirArenaAllocation, HirArithBinary, HirArrayLen, HirArraySegment,
    HirAssignExpr, HirAwait, HirAwaitTimeout, HirBitBinary, HirCallExpr, HirCastExpr, HirCmpBinary,
    HirCompoundExpr, HirConditional, HirCoroCreate, HirFieldExpr, HirFieldInit, HirIncDecExpr,
    HirIndexExpr, HirJoinCreate, HirLayoutQuery, HirLogicBinary, HirMatch, HirMatchArm,
    HirMatchType, HirMatchTypeArm, HirMatchTypePattern, HirNewArray, HirNullCoalesce,
    HirRangeBinary, HirSpawn, HirStructInit, HirTryUnwrap, HirTypeCheck, HirUnaryExpr, HirWaitOver,
};
pub use place_root::{Binding, PlaceStep, PlaceSteps};
pub use project::{ControlFlowRef, LiteralRef, MutationRef, ObjectAllocRef, OperatorRef, PlaceRef};
pub use realloc::HirReallocSource;
pub use roundtrip::FoldedRoundTrip;
pub use storage_origin::StorageOrigin;
pub use unwind_edge::{UnwindCleanups, UnwindEdge, UnwindReplay, WithheldLevel};
pub use writes::{ExprWrite, WriteReach};
