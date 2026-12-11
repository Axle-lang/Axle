// A `int_to_ptr` site in codegen, outside every allow-listed door: the finding
// this fixture exists to produce.
pub fn cell(cg: &mut Cg, raw: u64) -> Result<u32, E> {
    let p = cg.ir().int_to_ptr(raw, cg.pointer_type(), "cell")?;
    Ok(cg.tag(p))
}
