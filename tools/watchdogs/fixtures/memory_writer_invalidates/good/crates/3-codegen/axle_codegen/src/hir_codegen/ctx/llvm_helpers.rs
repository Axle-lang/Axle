//! Where the three facades call the kernel — the point of the file.
impl<'ctx> ProgramCodegen<'ctx, '_> {
    pub(in crate::hir_codegen) fn memset_buffer(&mut self, ptr: P, align: u32, byte: I, len: I) -> R {
        self.ir().memset(ptr, align, byte, len)?;
        self.invalidate_loads_through_buffer();
        Ok(())
    }
}
