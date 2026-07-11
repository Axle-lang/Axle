//! Closure environment — the captured-binding contract a capturing
//! lambda value carries alongside its code pointer.
//!
//! Every Axle function value lowers to a uniform fat pointer
//! `{ ptr code, ptr env }`. `env` is null for a bare function or a
//! non-capturing lambda; a **capturing** closure points it at an
//! environment struct whose fields are the captured bindings. A
//! [`HirClosure`] describes that capture set and how the environment is
//! stored; [`ClosureEnvLayout`] describes the LLVM field types codegen
//! sizes and lays the struct out from. A [`HirFunction`](crate::HirFunction)
//! whose `closure_env` is `Some(_)` takes the closure calling convention:
//! the opaque `ptr env` is the **trailing** LLVM parameter (ignored when
//! the function captures nothing), so the real user parameters keep their
//! natural LLVM slots.
//!
//! Stage 1 captures by value only scalar bindings (`is_by_value_scalar`);
//! everything else is rejected in sema with a pointed diagnostic.

use crate::ids::{LocalId, ParamId};
use crate::ty::HirType;

/// The field types of a closure's captured environment, in capture
/// order. Empty for a non-capturing function value (the env pointer is
/// null and never dereferenced).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ClosureEnvLayout {
    /// LLVM-lowerable types of the captured bindings, in the order they
    /// are stored into the environment struct.
    pub field_tys: Vec<HirType>,
}

/// Where the captured environment struct lives. Sema's escape analysis
/// stamps this: a closure proven not to outlive its creating frame keeps
/// its environment on the stack; one that escapes (returned / stored /
/// spawned) keeps it on the heap. Stage 1 emits only [`EnvTier::Stack`]
/// and [`EnvTier::Heap`]; [`EnvTier::Shared`] is reserved for a later
/// stage (refcounted environments shared across closures).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EnvTier {
    /// Entry-block `alloca` in the creating frame — reclaimed with the
    /// frame, no teardown.
    Stack,
    /// A single `malloc`'d environment owned by the closure value —
    /// freed once at scope exit via [`crate::HirStmtKind::DropClosureEnv`].
    Heap,
    /// A refcounted environment (reserved; not emitted in Stage 1).
    Shared,
}

/// The enclosing binding a closure captures. Read in the *creating*
/// frame (the frame that builds the closure value), so escape and
/// ownership analyses see the captured value as a normal read of the
/// source binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CaptureSource {
    /// An enclosing local binding.
    Local(LocalId),
    /// An enclosing parameter.
    Param(ParamId),
    /// The enclosing method's `self` receiver (rejected in Stage 1).
    SelfRecv,
}

/// How a captured binding is moved into the environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CaptureMode {
    /// The captured value is a by-value scalar copy (Stage 1). The
    /// enclosing binding is untouched; the environment holds an
    /// independent copy.
    ByValueCopy,
    /// The captured owning value is moved into the environment (reserved).
    ByValueMove,
    /// The environment borrows the enclosing binding (reserved).
    Borrow,
}

/// One captured binding: its source, its type, how it is captured, and
/// whether capturing it must bump a refcount (never in Stage 1 — scalars
/// are refcount-neutral).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Capture {
    /// The enclosing binding this field captures.
    pub source: CaptureSource,
    /// The captured value's type (the environment field type).
    pub ty: HirType,
    /// How the value enters the environment.
    pub mode: CaptureMode,
    /// `true` when storing the capture must increment a refcount
    /// (`Shared<T>` co-ownership). Always `false` in Stage 1.
    pub refcount_on_capture: bool,
}

/// A capturing lambda value: the hoisted code (`fid`), its ordered
/// capture set, and where the captured environment is stored. Codegen
/// builds the environment from `captures` (each read in the creating
/// frame), then assembles the fat `{ code, env }` value. A non-capturing
/// lambda keeps [`crate::HirExprKind::FnValue`] instead.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirClosure {
    /// The hoisted top-level function carrying the closure ABI (the env
    /// is its trailing LLVM parameter).
    pub fid: crate::ids::FunctionId,
    /// The captured bindings, in environment-field order (first-seen).
    pub captures: Vec<Capture>,
    /// Where the environment struct is stored.
    pub env_tier: EnvTier,
}
