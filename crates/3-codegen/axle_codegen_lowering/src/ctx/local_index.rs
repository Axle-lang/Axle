//! Per-function `LocalId → HirLocal` resolution.
//!
//! `current_local` is on the per-expression hot path, so
//! [`build_local_index`](ProgramCodegen::build_local_index) builds a dense
//! `LocalId → position in f.locals` index once per function. It stores
//! offsets into the HIR's own table, never a copy of a stamped field,
//! and `current_local` borrows straight off `hir.functions[..].locals`.

use axle_hir::program::HirLocal;

use super::emit_state::LOCAL_INDEX_NONE;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// The `HirLocal` of binding `id` in the function being emitted; `None`
    /// outside `emit_body` or for an id the HIR table never registered
    /// (match-pattern binders). O(1) through the index
    /// [`Self::build_local_index`] builds.
    pub(crate) fn current_local(
        &self,
        id: axle_hir_core::ids::LocalId,
    ) -> Option<&'hir axle_hir::program::HirLocal> {
        let f = self.current_fn()?;
        let pos = *self.state.bindings.position_of_local.get(id.index())?;
        if pos == LOCAL_INDEX_NONE {
            return None;
        }
        f.locals.get(pos as usize)
    }

    /// The `HirParameter` with id `id` in the function being emitted. A linear
    /// scan: a refcount node over a bare parameter is rare and a signature is
    /// short.
    pub(crate) fn current_param(
        &self,
        id: axle_hir_core::ids::ParamId,
    ) -> Option<&'hir axle_hir::program::HirParameter> {
        self.current_fn()?.params.iter().find(|p| p.id == id)
    }

    /// Rebuild the per-function `LocalId → f.locals position` index
    /// for the function `f` about to be emitted. Called once from
    /// `emit_body`, after `current_fn_id` is set. The index is sized to
    /// the largest `LocalId + 1` and pre-filled with
    /// [`LOCAL_INDEX_NONE`](super::emit_state::LOCAL_INDEX_NONE) so a
    /// gap in the id space resolves to `None` rather than aliasing a
    /// neighbouring local.
    pub(crate) fn build_local_index(
        &mut self,
        f: &axle_hir::program::HirFunction,
    ) -> Result<(), CodegenError> {
        fill_positions(
            &mut self.state.bindings.position_of_local,
            &f.name,
            &f.locals,
        )
    }
}

/// Fill `index` with `LocalId → position in locals`, reusing its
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
    let Some(max_id) = locals.iter().map(|l| l.id).max() else {
        return Ok(());
    };
    // `saturating_add(1)` mirrors `DenseMap::insert`'s guard: on a 32-bit host
    // `max_id == u32::MAX` (the `LOCAL_INDEX_NONE` sentinel) would overflow
    // `usize + 1`. `max_id` is bounded far below that in practice, so the guard
    // never triggers — it keeps the two vec-sizing sites consistent.
    index.resize((max_id.index()).saturating_add(1), LOCAL_INDEX_NONE);
    for (pos, local) in locals.iter().enumerate() {
        let slot = &mut index[local.id.index()];
        if *slot != LOCAL_INDEX_NONE {
            return Err(internal_err(msg::duplicate_local_id(
                fn_name, local.id, *slot, pos as u32,
            )));
        }
        *slot = pos as u32;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::LocalId;

    use axle_hir::program::HirLocal;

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
