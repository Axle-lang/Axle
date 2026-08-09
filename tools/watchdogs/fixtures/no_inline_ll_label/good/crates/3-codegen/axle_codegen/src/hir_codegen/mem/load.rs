//! Fixture: the legitimate codegen-side forms. Must be accepted.
use crate::labels;

fn load_field(cg: &mut ProgramCodegen, ptr: PointerValue, i: usize) -> Result<(), CodegenError> {
    // A named constant from the central table.
    let header = cg.ir().load(i64_ty, ptr, labels::LL_HEAP_PTR_LOAD)?;
    // A parameterised factory from the same table.
    let slot = cg.ir().load(i64_ty, ptr, &labels::ll_field_gep(i))?;
    // inkwell's unnamed-value idiom: no label at all.
    let anon = cg.ir().load(i64_ty, ptr, "")?;
    Ok(())
}
