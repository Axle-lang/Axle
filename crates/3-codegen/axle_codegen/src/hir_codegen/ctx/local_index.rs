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

use axle_hir::{HirLocal, ParamRcConvention};

use super::emit_state::LOCAL_INDEX_NONE;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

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
        let f = self.current_fn()?;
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
        self.current_fn()?.params.iter().find(|p| p.id == id)
    }

    /// `true` when parameter `id` carries the `Borrows` refcount convention
    /// (`param_rc_convention` proved it non-retaining + caller-dominated), so its
    /// co-ownership inc/dec is net-zero and the refcount lowering skips the count
    /// bump. Reads the sema stamp — sema decides, codegen reads.
    pub(in crate::hir_codegen) fn param_is_borrows(&self, id: axle_hir::ParamId) -> bool {
        self.current_param(id)
            .is_some_and(|p| p.rc_convention == ParamRcConvention::Borrows)
    }

    /// Rebuild the per-function `LocalId.0 → f.locals position` index
    /// for the function `f` about to be emitted. Called once from
    /// `emit_body`, after `current_fn_id` is set. The index is sized to
    /// the largest `LocalId.0 + 1` and pre-filled with
    /// [`LOCAL_INDEX_NONE`](super::emit_state::LOCAL_INDEX_NONE) so a
    /// gap in the id space resolves to `None` rather than aliasing a
    /// neighbouring local.
    pub(in crate::hir_codegen) fn build_local_index(
        &mut self,
        f: &axle_hir::HirFunction,
    ) -> Result<(), CodegenError> {
        fill_positions(&mut self.state.bindings.local_index, &f.name, &f.locals)
    }
}

/// Fill `index` with `LocalId.0 → position in locals`, reusing its
/// allocation. Every id not in `locals` reads `LOCAL_INDEX_NONE`.
///
/// Two `HirLocal`s carrying one `LocalId` are a sema-side write-once
/// violation — the shape a minter seeded from `locals.len()` produces, since
/// `f.locals` carries holes — and this is the only place that sees both
/// entries. Last-writer-wins would keep the index total and hand
/// `current_local` whichever binding came second, so a wrong `slot_class`
/// or `static_buf_count` with nothing red; the build refuses instead, with a
/// typed error so the refusal holds in a release compiler too.
fn fill_positions(
    index: &mut Vec<u32>,
    fn_name: &str,
    locals: &[HirLocal],
) -> Result<(), CodegenError> {
    index.clear();
    let Some(max_id) = locals.iter().map(|l| l.id.0).max() else {
        return Ok(());
    };
    // `saturating_add(1)` mirrors `DenseMap::insert`'s guard: on a
    // 32-bit host `max_id == u32::MAX` (the `LOCAL_INDEX_NONE`
    // sentinel value) would overflow `usize + 1`. `max_id` is bounded
    // far below that by `MAX_FUNCTION_PARAMS` / size limits in
    // practice, so the guard never triggers — it keeps the two
    // vec-sizing sites defensively consistent.
    index.resize((max_id as usize).saturating_add(1), LOCAL_INDEX_NONE);
    for (pos, local) in locals.iter().enumerate() {
        let slot = &mut index[local.id.0 as usize];
        if *slot != LOCAL_INDEX_NONE {
            return Err(internal_err(msg::duplicate_local_id(
                fn_name, local.id.0, *slot, pos as u32,
            )));
        }
        *slot = pos as u32;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_hir::{HirLocal, LocalId};

    use super::{fill_positions, LOCAL_INDEX_NONE};

    fn local(id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("v{id}"),
            ..Default::default()
        }
    }

    /// Sparse ids index to their positions and every gap reads the
    /// sentinel, so a hole in the id space aliases nothing.
    #[test]
    fn test_fill_positions_sparse_ids_leave_gaps_at_none() {
        let mut index = Vec::new();
        fill_positions(&mut index, "f", &[local(0), local(5), local(2)]).expect("distinct ids");
        assert_eq!(
            index,
            vec![
                0,
                LOCAL_INDEX_NONE,
                2,
                LOCAL_INDEX_NONE,
                LOCAL_INDEX_NONE,
                1
            ]
        );
    }

    #[test]
    fn test_fill_positions_no_locals_is_empty() {
        let mut index = vec![7, 7];
        fill_positions(&mut index, "f", &[]).expect("no locals is a valid table");
        assert!(index.is_empty());
    }

    /// Two bindings with one id are the write-once violation this index
    /// is the last to see; the build refuses with a typed error rather
    /// than keeping the second in silence — in a release build as well.
    #[test]
    fn test_fill_positions_duplicate_id_is_refused() {
        let mut index = Vec::new();
        let err = fill_positions(&mut index, "f", &[local(1), local(3), local(3)])
            .expect_err("one id on two bindings is refused");
        assert!(
            err.to_string().contains("duplicate LocalId 3"),
            "the error names the id: {err}"
        );
    }
}
