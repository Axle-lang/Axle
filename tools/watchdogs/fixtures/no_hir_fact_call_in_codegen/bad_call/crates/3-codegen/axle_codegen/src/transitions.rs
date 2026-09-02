//! A lowerer that asks the shape question at emission.

fn emit(cg: &mut ProgramCodegen, inner: &HirExpr) {
    let nullability = PointerNullability::of_operand(inner);
    emit_dec(cg, nullability);
}
