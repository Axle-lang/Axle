//! Per-function state snapshot machinery used to lower nested
//! functions.
//!
//! [`FunctionSnapshot`] captures the parent frame's
//! `scope` / `current_locals` / id-counters / `current_class` /
//! `current_self_param`. [`LowerCtx::save_function_state`] resets
//! the live fields and returns the snapshot;
//! [`LowerCtx::restore_function_state`] swaps them back. The
//! [`LowerFnCtx`] RAII guard wires both ends so the parent frame
//! survives even if the nested-body lowering panics.
//!
//! Per-function id allocators (`alloc_hir_node_id`, `alloc_local_id`,
//! `alloc_param_id`) and the `begin_function` / `reset_function_ids`
//! shorthand also live here — they're operationally part of the
//! function-lifecycle dance.

use super::super::bounds::BoundsScope;
use super::super::null_scope::NullScope;
use super::super::scope::ScopeEnv;
use super::lower_ctx::LowerCtx;
use axle_hir::{HirLocal, HirNodeId, LocalId, ParamId, TypeId};

/// Opaque snapshot of the per-function fields of [`LowerCtx`]. Captured
/// by [`LowerCtx::save_function_state`] before lowering a nested
/// declaration, restored by [`LowerCtx::restore_function_state`] once
/// the nested body has been pushed onto `program.functions`.
///
/// `bounds_scope` and `null_scope` are documented as per-function
/// frames on `LowerCtx`. Without snapshotting them, a nested fn
/// declared inside `if (x != null) { fn helper() { … } }` would
/// inherit the parent's null-narrowing — and conversely the parent's
/// scope could end up mutated by the nested-body walk. Audit §4.2.
pub struct FunctionSnapshot {
    scope: ScopeEnv,
    current_locals: Vec<HirLocal>,
    next_local_id: u32,
    next_param_id: u32,
    current_class: Option<TypeId>,
    current_self_param: Option<ParamId>,
    bounds_scope: BoundsScope,
    null_scope: NullScope,
}

impl LowerCtx {
    /// Mint a fresh [`HirNodeId`]. Ids start at 0 and increase
    /// monotonically — they are opaque tokens, not indices into any
    /// vector.
    ///
    /// The counter lives on `LowerCtx` during lowering (this method)
    /// and is transferred to `HirProgram::next_node_id` at the end
    /// of `build_with_ctx` so Phase 2 passes (`inline_trivial`) can
    /// mint additional ids on top of the same high-water mark.
    pub fn alloc_hir_node_id(&mut self) -> HirNodeId {
        let id = HirNodeId::new(self.next_hir_node_id);
        self.next_hir_node_id += 1;
        id
    }

    /// Read-only view on the next-id counter, used by
    /// `build_with_ctx` to seed `HirProgram::next_node_id` once
    /// lowering is done.
    pub fn next_hir_node_id(&self) -> u32 {
        self.next_hir_node_id
    }

    /// Mint a fresh [`LocalId`]. Per-function numbering is the
    /// caller's responsibility; this helper just hands out the
    /// next unused value.
    pub fn alloc_local_id(&mut self) -> LocalId {
        let id = LocalId::new(self.next_local_id);
        self.next_local_id += 1;
        id
    }

    /// Mint a fresh [`ParamId`].
    pub fn alloc_param_id(&mut self) -> ParamId {
        let id = ParamId::new(self.next_param_id);
        self.next_param_id += 1;
        id
    }

    /// Reset the per-function id counters. Called by
    /// `function::convert{,_method}` at entry so every function
    /// starts from `ParamId(0)` / `LocalId(0)`. That convention is
    /// load-bearing on the codegen side: `hir_codegen::bind_parameters`
    /// indexes `cg.params` by raw `ParamId.0`, and
    /// `hir_codegen::aggregates::this_expr` hardcodes `Param(0)` as
    /// the implicit `self`.
    pub fn reset_function_ids(&mut self) {
        self.next_param_id = 0;
        self.next_local_id = 0;
    }

    /// Begin lowering a fresh function body. Consolidates the three
    /// resets every `function::convert_*` needs at the top.
    pub fn begin_function(&mut self) {
        self.scope.reset();
        self.current_locals.clear();
        self.reset_function_ids();
    }

    /// Snapshot the per-function state before lowering a **nested**
    /// function. Pairs with [`Self::restore_function_state`].
    ///
    /// After saving, the context looks like a blank slate so
    /// `function::convert` can run normally — the caller restores
    /// the parent's state once the nested body has been lowered
    /// and pushed onto `program.functions`.
    pub fn save_function_state(&mut self) -> FunctionSnapshot {
        FunctionSnapshot {
            scope: std::mem::replace(&mut self.scope, ScopeEnv::new()),
            current_locals: std::mem::take(&mut self.current_locals),
            next_local_id: std::mem::replace(&mut self.next_local_id, 0),
            next_param_id: std::mem::replace(&mut self.next_param_id, 0),
            current_class: self.current_class.take(),
            current_self_param: self.current_self_param.take(),
            bounds_scope: std::mem::replace(&mut self.bounds_scope, BoundsScope::new()),
            null_scope: std::mem::replace(&mut self.null_scope, NullScope::new()),
        }
    }

    /// Restore state captured by [`Self::save_function_state`].
    pub fn restore_function_state(&mut self, snap: FunctionSnapshot) {
        self.scope = snap.scope;
        self.current_locals = snap.current_locals;
        self.next_local_id = snap.next_local_id;
        self.next_param_id = snap.next_param_id;
        self.current_class = snap.current_class;
        self.current_self_param = snap.current_self_param;
        self.bounds_scope = snap.bounds_scope;
        self.null_scope = snap.null_scope;
    }
}

/// RAII guard for nested-function lowering. Snapshots the parent
/// frame's per-function state at construction (resetting the live
/// fields to a blank slate), and restores the snapshot on Drop —
/// even if the body lowering panics or returns early.
///
/// Replaces the manual `save_function_state` /
/// `restore_function_state` pair in
/// [`crate::hir_builder::stmt::lower_nested_function`]; the parent
/// frame survives the nested walk by construction.
///
/// `Deref` / `DerefMut` to `LowerCtx` so existing call sites that
/// take `&mut LowerCtx` don't need a signature change — pass
/// `&mut *guard` (or rely on auto-deref).
pub struct LowerFnCtx<'a> {
    ctx: &'a mut LowerCtx,
    snapshot: Option<FunctionSnapshot>,
}

impl<'a> LowerFnCtx<'a> {
    /// Snapshot the parent's per-function state and reset to a
    /// blank slate ready for lowering a nested fn.
    pub fn new(ctx: &'a mut LowerCtx) -> Self {
        let snapshot = Some(ctx.save_function_state());
        Self { ctx, snapshot }
    }
}

impl<'a> std::ops::Deref for LowerFnCtx<'a> {
    type Target = LowerCtx;
    fn deref(&self) -> &LowerCtx {
        self.ctx
    }
}

impl<'a> std::ops::DerefMut for LowerFnCtx<'a> {
    fn deref_mut(&mut self) -> &mut LowerCtx {
        self.ctx
    }
}

impl<'a> Drop for LowerFnCtx<'a> {
    fn drop(&mut self) {
        if let Some(snap) = self.snapshot.take() {
            self.ctx.restore_function_state(snap);
        }
    }
}
