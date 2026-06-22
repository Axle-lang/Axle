//! Per-function state snapshot machinery used to lower nested
//! functions.
//!
//! The per-function state lives on a dedicated [`FunctionCtx`]
//! sub-struct inside `LowerCtx`. The snapshot is therefore a single
//! `mem::take(&mut self.fn_ctx)` (where `Default for FunctionCtx`
//! is wired to [`FunctionCtx::fresh`]) — any new per-fn field
//! added to `FunctionCtx` is captured automatically, so nested
//! functions cannot leak per-fn state (e.g. `bounds_scope`,
//! `null_scope`) into their parent.
//!
//! Per-function id allocators (`alloc_hir_node_id`, `alloc_local_id`,
//! `alloc_param_id`) and the `begin_function` shorthand also live
//! here — they're operationally part of the function-lifecycle dance.

use super::function_ctx::FunctionCtx;
use super::lower_ctx::LowerCtx;
use axle_hir::{HirNodeId, LocalId, ParamId};

/// Opaque snapshot of the per-function state of [`LowerCtx`]. Captured
/// by [`LowerCtx::save_function_state`] before lowering a nested
/// declaration, restored by [`LowerCtx::restore_function_state`] once
/// the nested body has been pushed onto `program.functions`.
///
/// Type alias for [`FunctionCtx`] — the snapshot IS the captured
/// per-fn state, so reusing the same type makes restore trivially
/// `*self.fn_ctx = snap`.
pub(crate) type FunctionSnapshot = FunctionCtx;

impl LowerCtx {
    /// Mint a fresh [`HirNodeId`]. Ids start at 0 and increase
    /// monotonically — they are opaque tokens, not indices into any
    /// vector.
    ///
    /// The counter lives on `LowerCtx` during lowering (this method)
    /// and is transferred to `HirProgram::next_node_id` by
    /// `SemaPipeline::freeze` so Phase 2 passes (`inline_trivial`) can
    /// mint additional ids on top of the same high-water mark.
    pub(crate) fn alloc_hir_node_id(&mut self) -> HirNodeId {
        let id = HirNodeId::new(self.next_hir_node_id);
        self.next_hir_node_id += 1;
        id
    }

    /// Read-only view on the next-id counter, used by
    /// `SemaPipeline::freeze` to seed `HirProgram::next_node_id` once
    /// lowering is done.
    pub(crate) fn next_hir_node_id(&self) -> u32 {
        self.next_hir_node_id
    }

    /// Write-back the next-id counter after an out-of-band id minting
    /// session (generic-instantiation body substitution). The caller
    /// owns the increment loop; this method only republishes the
    /// post-loop high-water mark so subsequent `alloc_hir_node_id`
    /// calls keep handing out fresh ids.
    pub(crate) fn set_next_hir_node_id(&mut self, v: u32) {
        self.next_hir_node_id = v;
    }

    /// Mint a fresh [`LocalId`]. Per-function numbering is the
    /// caller's responsibility; this helper just hands out the
    /// next unused value.
    pub(crate) fn alloc_local_id(&mut self) -> LocalId {
        let id = LocalId::new(self.fn_ctx.next_local_id);
        self.fn_ctx.next_local_id += 1;
        id
    }

    /// Mint a fresh [`ParamId`].
    pub(crate) fn alloc_param_id(&mut self) -> ParamId {
        let id = ParamId::new(self.fn_ctx.next_param_id);
        self.fn_ctx.next_param_id += 1;
        id
    }

    /// Begin lowering a fresh function body. Installs a blank
    /// [`FunctionCtx`] so every per-function field starts from its
    /// default — the same guarantee the nested path gets via
    /// `mem::take`. Resetting en bloc (rather than clearing three
    /// fields by hand) means `unsafe_depth` / `bounds_scope` /
    /// `null_scope` / `type_scope` can never leak from the previous
    /// sequential function into this one, and any new per-fn field is
    /// reset automatically. `current_class` / `current_self_param` /
    /// `current_ctor_class` are set by `HirFunctionBuilder::build`
    /// *after* this call, so wiping them here is safe.
    pub(crate) fn begin_function(&mut self) {
        self.fn_ctx = FunctionCtx::fresh();
    }

    /// Snapshot the per-function state before lowering a **nested**
    /// function. Pairs with [`Self::restore_function_state`].
    ///
    /// After saving, the context looks like a blank slate so
    /// `function::convert` can run normally — the caller restores
    /// the parent's state once the nested body has been lowered
    /// and pushed onto `program.functions`.
    pub(crate) fn save_function_state(&mut self) -> FunctionSnapshot {
        self.fn_ctx.snapshot()
    }

    /// Restore state captured by [`Self::save_function_state`].
    pub(crate) fn restore_function_state(&mut self, snap: FunctionSnapshot) {
        self.fn_ctx.restore(snap);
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
pub(crate) struct LowerFnCtx<'a> {
    ctx: &'a mut LowerCtx,
    snapshot: Option<FunctionSnapshot>,
}

impl<'a> LowerFnCtx<'a> {
    /// Snapshot the parent's per-function state and reset to a
    /// blank slate ready for lowering a nested fn.
    pub(crate) fn new(ctx: &'a mut LowerCtx) -> Self {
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
