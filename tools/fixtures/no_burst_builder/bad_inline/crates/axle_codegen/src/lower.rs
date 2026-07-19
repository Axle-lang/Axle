//! Fixture: the inline form the gate always caught. Must be rejected.
fn lower(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    let sum = cg.mcg.builder.build_int_add(a, b, labels::LL_ADD)?;
    Ok(())
}
