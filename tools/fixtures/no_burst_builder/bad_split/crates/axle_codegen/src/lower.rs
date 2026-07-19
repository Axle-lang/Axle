//! Fixture: the same violation after rustfmt split the chain across lines.
//! This is the exact shape that let 68 raw builder calls pass the gate — the
//! dotted path `cg.mcg.builder.build_extract_value` appears on no single line.
fn lower(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    let value = cg
        .mcg
        .builder
        .build_extract_value(pair, 0, labels::LL_VAL)?;
    Ok(())
}
