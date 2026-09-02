//! The lowerer after the verdict became a field: it reads the stamp, and asks
//! the type — not the shape — where a type is genuinely the question.

fn emit(cg: &mut ProgramCodegen, recovery: &HirTryUnwrap) {
    let nullability = recovery.nullability;
    let elem = PointerNullability::of_direct_type(&recovery.inner.ty);
    emit_dec(cg, nullability, elem);
}

#[cfg(test)]
mod tests {
    /// A test may still reach for the shape helper.
    fn probe(e: &HirExpr) {
        let _ = PointerNullability::of_operand(e);
    }
}
