//! A caller, going through the facade: the invalidation comes with the write.
fn zero_fill(cg: &mut ProgramCodegen<'_, '_>, dst: P, align: u32, byte: I, total: I) -> R {
    cg.memset_buffer(dst, align, byte, total)?;
    Ok(())
}
