//! Fixture: the legitimate forms. Must be accepted.
fn lower(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    // Ops go through the guarded builder.
    let sum = cg.ir().int_add(a, b, labels::LL_ADD)?;
    let value = cg.ir().extract_value(pair, 0, labels::LL_VAL)?;
    // The documented exception: inkwell marks the general GEP unsafe.
    // SAFETY: `off` is in-bounds per the stamped header layout.
    let slot = unsafe {
        cg.mcg
            .builder
            .build_in_bounds_gep(i8_ty, ptr, &[off], labels::LL_SLOT)?
    };
    Ok(())
}
