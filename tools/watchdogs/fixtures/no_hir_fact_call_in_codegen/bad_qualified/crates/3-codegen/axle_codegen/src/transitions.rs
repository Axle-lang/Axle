//! The same call written through its full path — the spelling a gate that
//! matched on `PointerNullability::` alone would miss.

fn emit(cg: &mut ProgramCodegen, inner: &HirExpr) {
    let nullability = super::refcount::PointerNullability::of_operand(inner);
    emit_dec(cg, nullability);
}
