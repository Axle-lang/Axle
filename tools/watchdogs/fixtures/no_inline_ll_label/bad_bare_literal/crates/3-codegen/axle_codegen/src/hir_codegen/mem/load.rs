//! Fixture: a label spelled as a bare string literal at the builder call,
//! never passing through `labels.rs`. No `format!` anywhere, so the gate's
//! original format!-only pattern saw nothing — the label is just as inline.
use crate::labels;

fn load_field(cg: &mut ProgramCodegen, ptr: PointerValue) -> Result<(), CodegenError> {
    let header = cg.ir().load(i64_ty, ptr, "header.len.load")?;
    let count = cg.ir().load(i64_ty, ptr, labels::LL_COUNT)?;
    Ok(())
}
