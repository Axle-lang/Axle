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
