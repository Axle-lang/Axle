//! The L0 host of a fact derived from an expression's shape.

impl PointerNullability {
    /// Reads the operand's shape, not merely its type.
    pub fn of_operand(operand: &HirExpr) -> Self {
        if reads_out_of_a_container(operand) {
            PointerNullability::MaybeNull
        } else {
            PointerNullability::NonNull
        }
    }
}

impl PointerNullability {
    /// A type is data codegen must read; this one stays legal at a call site.
    pub fn of_direct_type(ty: &HirType) -> Self {
        if ty.is_nonnull_pointer() {
            PointerNullability::NonNull
        } else {
            PointerNullability::MaybeNull
        }
    }
}
