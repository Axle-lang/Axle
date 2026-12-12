//! The write door of [`HirArenaAllocation::finalizer`].

use axle_hir_core::ids::FunctionId;

use super::HirArenaAllocation;

impl HirArenaAllocation {
    /// Stamp [`Self::finalizer`] — the fact's one write door (CONV-040).
    /// `hir_passes::escape::arena` concludes it when the site joins the arena,
    /// and `hir_analyses::field_inline` clears it for a child that lives inside
    /// its parent's storage.
    pub fn set_finalizer(&mut self, finalizer: Option<FunctionId>) {
        self.finalizer = finalizer;
    }
}
