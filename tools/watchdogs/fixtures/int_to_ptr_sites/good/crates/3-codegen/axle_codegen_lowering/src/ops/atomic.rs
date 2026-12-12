// A `int_to_ptr` site in an allow-listed door (`hir_codegen/ops/atomic.rs`): the
// atomic handle is carried as an address, so the reconstruction is legitimate.
pub fn cell(cg: &mut Cg, raw: u64) -> Result<u32, E> {
    let p = cg.ir().int_to_ptr(raw, cg.pointer_type(), "cell")?;
    Ok(cg.tag(p))
}
