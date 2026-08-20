//! Fixture: the write exemption must not shelter a read beside it.
//!
//! `self.indices = ` is exempt because populating the table is not reading it.
//! The exemption is anchored on the assignment, so the lookup below — in the
//! very same module — is still a violation. A file-level exemption would have
//! accepted both, which is how a carrier's own module becomes the one place
//! any lowerer can be moved to in order to escape the rule.

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    fn build(&mut self, hir: &'hir HirProgram) {
        self.indices = axle_hir::TypeIndices::compute(hir);
        let ctor = self.indices.constructors.get(&self.entry_class);
        self.entry_ctor = ctor.copied();
    }
}
