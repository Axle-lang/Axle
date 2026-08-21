//! Fixture: building the table is not reading it.
//!
//! The one exempt statement, on its own. Populating `indices` is what makes
//! the reading surface answerable at all; the exemption is the assignment,
//! not this file.

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    fn build(&mut self, hir: &'hir HirProgram) {
        self.indices = axle_hir::TypeIndices::compute(hir);
    }
}
