//! A raw write. Rustfmt has split the receiver from the call, which is the
//! shape a gate keyed on the joined `cg.ir().memset(` would walk straight past.
fn zero_fill(cg: &mut ProgramCodegen<'_, '_>, dst: P, align: u32, byte: I, total: I) -> R {
    cg.ir()
        .memset(dst, align, byte, total)?;
    Ok(())
}
