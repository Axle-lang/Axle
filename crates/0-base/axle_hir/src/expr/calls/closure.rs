//! Closure environment — the captured-binding contract a capturing
//! lambda value carries alongside its code pointer.
//!
//! Every Axle function value lowers to a uniform fat pointer
//! `{ ptr code, ptr env }`. `env` is null for a bare function or a
//! non-capturing lambda; a **capturing** closure points it at an
//! environment struct whose fields are the captured bindings. A
//! [`HirClosure`] describes that capture set and how the environment is
//! stored; [`ClosureEnvLayout`] describes the LLVM field types codegen
//! sizes and lays the struct out from. A [`HirFunction`](crate::program::HirFunction)
//! whose `closure_env` is `Some(_)` takes the closure calling convention:
//! the opaque `ptr env` is the **trailing** LLVM parameter (ignored when
//! the function captures nothing), so the real user parameters keep their
//! natural LLVM slots.
//!
//! Stage 1 captures by value only scalar bindings (`is_by_value_scalar`);
//! everything else is rejected in sema with a pointed diagnostic.

use axle_hir_core::ids::{FunctionId, LocalId, ParamId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AllocEscape, PointerNullability};

use crate::expr::{HirExpr, HirExprKind};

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
/// its environment on the stack, as long as the handles it captured last
/// that long; any other keeps it on the heap. Stage 1 emits only [`EnvTier::Stack`]
/// and [`EnvTier::Heap`]; [`EnvTier::Shared`] is reserved for a later
/// stage (refcounted environments shared across closures).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EnvTier {
    /// Entry-block `alloca` in the creating frame — reclaimed with the
    /// frame, no teardown.
    Stack,
    /// A single `malloc`'d environment owned by the closure value —
    /// freed once at scope exit via [`crate::stmt::HirStmtKind::DropClosureEnv`].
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
/// whether capturing it must bump a refcount (a `Shared<T>` co-owned into
/// an escaping environment; a scalar copy is refcount-neutral).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Capture {
    /// The enclosing binding this field captures.
    pub source: CaptureSource,
    /// The captured value's type (the environment field type).
    pub ty: HirType,
    /// How the value enters the environment.
    pub mode: CaptureMode,
    /// `true` when storing the capture must increment a refcount:
    /// a `Shared<T>` captured into an **escaping** (heap) environment is
    /// co-owned, so the store bumps the strong count and the env teardown
    /// (`DropClosureEnv`) drops it. `false` for a scalar copy (refcount-
    /// neutral) and for a `Shared<T>` captured into a non-escaping (stack)
    /// environment, which merely *borrows* the source binding's reference.
    /// Stamped by escape analysis once the environment tier is known.
    pub refcount_on_capture: bool,
    /// Whether the captured value can be null despite its `HeapShared` type (its
    /// source bound from an unwritten `new Shared<T>[n]` slot), so the
    /// capture-time increment and the env teardown's decrement share one guard.
    /// Copied from [`crate::program::HirLocal::nullability`] by `hir_passes::local_nullability`
    /// for a [`CaptureSource::Local`]; a [`CaptureSource::Param`] keeps `MaybeNull`.
    #[serde(default)]
    pub nullability: PointerNullability,
}

/// A co-owned `Shared<T>` field of a closure environment that the env
/// teardown must `RefcountDec` before freeing the buffer. Stamped by
/// drop-insertion from the returned closure's capture set (each capture
/// whose [`Capture::refcount_on_capture`] is set); codegen reads it
/// verbatim and never re-derives which fields carry a refcount.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OwnedEnvField {
    /// Index of the co-owned field in the environment struct.
    pub index: FieldIndex,
    /// The `Shared<T>` payload class carrying a destructor, if any —
    /// invoked on the last-strong drop before `axle_shared_free`.
    pub class_id: Option<TypeId>,
    /// [`Capture::nullability`] of the source capture, read by the env
    /// teardown's `RefcountDec` for its null guard.
    #[serde(default)]
    pub nullability: PointerNullability,
}

/// A capturing lambda value: the hoisted code (`fid`), its ordered
/// capture set, and where the captured environment is stored. Codegen
/// builds the environment from `captures` (each read in the creating
/// frame), then assembles the fat `{ code, env }` value. A non-capturing
/// lambda keeps [`crate::expr::HirExprKind::FnValue`] instead.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirClosure {
    /// The hoisted top-level function carrying the closure ABI (the env
    /// is its trailing LLVM parameter).
    pub fid: FunctionId,
    /// The captured bindings, in environment-field order (first-seen).
    pub captures: Vec<Capture>,
    /// Where the environment struct is stored.
    pub env_tier: EnvTier,
    /// Whether the environment outlives the frame that created it — stamped by
    /// `axle_sema_passes::hir_passes::escape`'s mandatory analysis, read by its
    /// optional promotion when it decides [`EnvTier`].
    ///
    /// Separate from `env_tier` because they answer different questions: this is
    /// the *fact*, the tier is the *decision* taken on it. Reading the tier as
    /// the fact makes a skipped promotion indistinguishable from a proven
    /// escape. Not persisted — the analysis runs per compilation.
    #[serde(skip)]
    pub escape: AllocEscape,
}

impl Capture {
    /// Whether what is captured is a strong `Shared<T>`, whose count somebody must hold
    /// for as long as the environment is read.
    pub fn is_a_counted_handle(&self) -> bool {
        matches!(self.ty, HirType::HeapShared(_))
    }

    /// Stamp [`Self::nullability`] — the fact's one write door.
    /// `hir_passes::local_nullability` is the single pass that concludes it.
    pub fn set_nullability(&mut self, nullability: PointerNullability) {
        self.nullability = nullability;
    }

    /// Stamp [`Self::refcount_on_capture`] — the fact's one write door.
    /// `hir_passes::escape`'s promotion concludes it once the environment tier is
    /// known.
    pub fn set_refcount_on_capture(&mut self, refcount_on_capture: bool) {
        self.refcount_on_capture = refcount_on_capture;
    }
}

impl HirExpr {
    /// Whether this value may be a closure whose environment is on the heap and has no name
    /// yet: one made here, or one a call hands back.
    pub fn may_be_an_unnamed_environment(&self) -> bool {
        if !matches!(self.ty, HirType::Function(_)) {
            return false;
        }
        let mut values = self.value_leaves_through_casts().into_iter();
        values.any(|leaf| {
            let made_here = matches!(&leaf.kind, HirExprKind::Closure(closure)
                if closure.env_tier == EnvTier::Heap);
            made_here || matches!(leaf.kind, HirExprKind::Call(_))
        })
    }
}

impl HirClosure {
    /// Stamp [`Self::env_tier`] — the fact's one write door.
    /// `hir_passes::escape`'s promotion is the single pass that downgrades it.
    pub fn set_env_tier(&mut self, env_tier: EnvTier) {
        self.env_tier = env_tier;
    }

    /// Stamp [`Self::escape`] — the fact's one write door.
    /// `hir_passes::escape`'s mandatory analysis is the single pass that
    /// concludes it.
    pub fn set_escape(&mut self, escape: AllocEscape) {
        self.escape = escape;
    }
}
