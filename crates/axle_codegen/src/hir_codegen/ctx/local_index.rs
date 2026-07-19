//! Per-function `LocalId → HirLocal` resolution.
//!
//! `current_local` is on the per-expression hot path: every
//! alloca-backed local read consults it for the sema-stamped
//! `HirLocal` fields (`slot_class`, `owns_ffi_string`,
//! `static_buf_count`, `load_nonnull`). To keep that lookup O(1) the
//! per-function [`build_local_index`](ProgramCodegen::build_local_index)
//! builds a dense positional index `LocalId.0 → position in f.locals`
//! once at `emit_body` entry.
//!
//! The index stores *offsets* into the HIR's own locals table, never a
//! copy of a stamped field, so the CONV-004 "EmitState mirrors no
//! HIR-stamped fact" contract holds — `current_local` returns a borrow
//! straight off `hir.functions[..].locals`.

use super::emit_state::LOCAL_INDEX_NONE;
use super::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Direct lookup of the `HirLocal` for the binding with id `id`
    /// in the function currently being emitted. Returns `None`
    /// outside an active `emit_body` frame, or when the id is
    /// out-of-range (e.g. a freshly synthesised loop binding the
    /// HIR table never registered — match-pattern binders go through
    /// this path).
    ///
    /// Replaces the per-function `EmitState` HashMap mirrors
    /// (`local_slot_classes`, `owned_ffi_string_locals`,
    /// `heap_buf_sizes`): codegen reads the sema-stamped `HirLocal`
    /// fields directly through this helper.
    ///
    /// O(1): resolves through the per-function positional index
    /// (`LocalId.0 → position in f.locals`), built once at `emit_body`
    /// entry by [`Self::build_local_index`].
    pub(in crate::hir_codegen) fn current_local(
        &self,
        id: axle_hir::LocalId,
    ) -> Option<&'hir axle_hir::HirLocal> {
        let fid = self.state.bindings.current_fn_id?;
        let f = self.hir.functions.get(fid.0 as usize)?;
        let pos = *self.state.bindings.local_index.get(id.0 as usize)?;
        if pos == LOCAL_INDEX_NONE {
            return None;
        }
        f.locals.get(pos as usize)
    }

    /// The `HirParameter` for the parameter with id `id` in the function
    /// currently being emitted. Returns `None` outside an active
    /// `emit_body` frame, or when no parameter carries that id.
    ///
    /// A linear scan of `f.params` (never the per-expression hot path — a
    /// refcount node over a bare parameter is rare, and a signature carries
    /// at most `MAX_FUNCTION_PARAMS` slots), returning a borrow straight off
    /// the HIR so codegen reads the sema-stamped `rc_convention` /
    /// `abi_attrs` fields without mirroring them (CONV-004).
    pub(in crate::hir_codegen) fn current_param(
        &self,
        id: axle_hir::ParamId,
    ) -> Option<&'hir axle_hir::HirParameter> {
        let fid = self.state.bindings.current_fn_id?;
        let f = self.hir.functions.get(fid.0 as usize)?;
        f.params.iter().find(|p| p.id == id)
    }

    /// `true` when parameter `id` carries the `Borrows` refcount convention
    /// (`param_rc_convention` proved it non-retaining + caller-dominated), so its
    /// co-ownership inc/dec is net-zero and the refcount lowering skips the count
    /// bump. Reads the sema stamp — sema decides, codegen reads.
    pub(in crate::hir_codegen) fn param_is_borrows(&self, id: axle_hir::ParamId) -> bool {
        self.current_param(id)
            .is_some_and(|p| p.rc_convention == axle_hir::ParamRcConvention::Borrows)
    }

    /// Rebuild the per-function `LocalId.0 → f.locals position` index
    /// for the function `f` about to be emitted. Called once from
    /// `emit_body`, after `current_fn_id` is set. The index is sized to
    /// the largest `LocalId.0 + 1` and pre-filled with
    /// [`LOCAL_INDEX_NONE`](super::emit_state::LOCAL_INDEX_NONE) so a
    /// gap in the id space resolves to `None` rather than aliasing a
    /// neighbouring local.
    pub(in crate::hir_codegen) fn build_local_index(&mut self, f: &axle_hir::HirFunction) {
        let max_id = f.locals.iter().map(|l| l.id.0).max();
        let index = &mut self.state.bindings.local_index;
        index.clear();
        let Some(max_id) = max_id else {
            return;
        };
        // `saturating_add(1)` mirrors `DenseMap::insert`'s guard: on a
        // 32-bit host `max_id == u32::MAX` (the `LOCAL_INDEX_NONE`
        // sentinel value) would overflow `usize + 1`. `max_id` is bounded
        // far below that by `MAX_FUNCTION_PARAMS` / size limits in
        // practice, so the guard never triggers — it keeps the two
        // vec-sizing sites defensively consistent.
        index.resize((max_id as usize).saturating_add(1), LOCAL_INDEX_NONE);
        for (pos, local) in f.locals.iter().enumerate() {
            // A duplicate `LocalId` would be a sema-side write-once
            // violation; last-writer-wins keeps the index total and
            // the build O(L), and `current_local` stays a pure read.
            index[local.id.0 as usize] = pos as u32;
        }
    }
}
