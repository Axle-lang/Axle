//! Per-function state extracted from [`LowerCtx`] (audit
//! `AXLE_HIR_AUDIT_REPORT.md` §10.4).
//!
//! `LowerCtx` historically mixed per-program state (the
//! `HirProgram` under construction, the error sink, the naming
//! cache) with per-function state (the lexical scope, the locals
//! buffer, the current class / self / bounds / null narrowing,
//! the per-function id counters). The mixed layout meant
//! `save_function_state` / `restore_function_state` had to enumerate
//! every per-fn field by hand — a recurring maintenance trap (audit
//! §4.2: nested-function lowering used to leak `bounds_scope` and
//! `null_scope` into the parent because both were forgotten on the
//! save side).
//!
//! Splitting the per-fn state into [`FunctionCtx`] makes the snapshot
//! a `mem::replace(self, FunctionCtx::fresh())`: any new per-fn field
//! is automatically captured, and the bug class is closed
//! structurally.

use super::super::bounds::BoundsScope;
use super::super::null_scope::NullScope;
use super::super::scope::ScopeEnv;
use axle_hir::{HirLocal, ParamId, TypeId};

/// Per-function lowering state. Reset by `LowerCtx::begin_function`
/// at the entry of every function body; snapshotted en bloc by
/// `LowerCtx::save_function_state` when a nested function is about
/// to be lowered.
pub struct FunctionCtx {
    /// Lexical scope for name resolution (Identifier → Local/Param).
    pub(crate) scope: ScopeEnv,
    /// Locals introduced by the function currently being converted.
    /// Drained and attached to the resulting `HirFunction` at the
    /// end of function assembly.
    pub(crate) current_locals: Vec<HirLocal>,
    /// `Some(class_id)` while lowering the body of a class method,
    /// else `None`. Used by `identifier::check` to resolve a bare
    /// name (`closed`) as an implicit `self.closed` when the current
    /// class has a field of that name.
    pub(crate) current_class: Option<TypeId>,
    /// `ParamId` of the implicit `self` parameter injected by
    /// `function::convert_method`. Used by `access::self_field_ref`
    /// so the `this` receiver is never hardcoded as `ParamId(0)`.
    pub(crate) current_self_param: Option<ParamId>,
    /// Compile-time integer-range table for the current function.
    pub(crate) bounds_scope: BoundsScope,
    /// Null-narrowing table for the current function.
    pub(crate) null_scope: NullScope,
    /// Per-function `LocalId` counter (see
    /// `LowerCtx::reset_function_ids` for the rationale).
    pub(in crate::hir_builder) next_local_id: u32,
    /// Per-function `ParamId` counter.
    pub(in crate::hir_builder) next_param_id: u32,
}

impl FunctionCtx {
    /// Fresh per-fn state — a blank slate for a new function body.
    pub fn fresh() -> Self {
        Self {
            scope: ScopeEnv::new(),
            current_locals: Vec::new(),
            current_class: None,
            current_self_param: None,
            bounds_scope: BoundsScope::new(),
            null_scope: NullScope::new(),
            next_local_id: 0,
            next_param_id: 0,
        }
    }

    /// Replace `*self` with [`Self::fresh`], returning the old state
    /// so the caller can restore it later. The atomic en-bloc swap
    /// is the whole point of this struct: any new per-fn field is
    /// snapshotted automatically without having to update
    /// `save_function_state` by hand.
    pub fn snapshot(&mut self) -> FunctionCtx {
        std::mem::take(self)
    }

    /// Restore a previously-captured snapshot.
    pub fn restore(&mut self, snap: FunctionCtx) {
        *self = snap;
    }
}

impl Default for FunctionCtx {
    fn default() -> Self {
        Self::fresh()
    }
}
