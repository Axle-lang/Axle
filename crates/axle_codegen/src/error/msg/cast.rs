//! Cast / coercion / category-mismatch diagnostics.

/// `Reinterpret` only makes sense between same-LLVM-category
/// values (int↔int, float↔float, ptr↔ptr). Any other shape is a
/// sema bug — the type checker should have routed to
/// `IntToFloat` / `FloatToInt` / `Upcast` / `Downcast` instead.
/// Refusing here surfaces the bug loudly instead of producing
/// IR with mismatched value/type categories that the LLVM
/// verifier rejects (or worse, silently UB).
pub fn reinterpret_type_mismatch(
    got: inkwell::values::BasicValueEnum<'_>,
    expected: inkwell::types::BasicTypeEnum<'_>,
) -> String {
    format!(
        "Reinterpret cast across incompatible LLVM categories: \
         got {got:?}, expected {expected:?}. This is a sema bug — \
         reinterpret requires same-category operands. \
         Use IntToFloat / FloatToInt / Upcast / Downcast for \
         cross-category conversions."
    )
}

/// `parent as Child` needs a runtime type check — reading child
/// fields through a parent pointer would land at offsets that
/// don't exist in the parent layout. Refused until RTTI
/// lowering (tag slot + typeinfo globals + throw
/// ClassCastException) lands as a separate feature.
pub const DOWNCAST_NEEDS_RTTI: &str = "downcast (parent -> child) requires a runtime type check; \
     RTTI lowering (TypeId tag slot + typeinfo globals + ClassCastException throw) \
     is not yet implemented. Use a sema-side `is`-check fallback or a tagged enum \
     until the RTTI feature lands. Tracked in \
     `.claude/audit/failures/axle_unfinished_audit.md` (Downcast / RTTI runtime check) \
     and the language-design spec at `.claude/docs/specs/11-LANGUAGE-DESIGN.md`.";

/// Numeric coercion's source value isn't an int/float when
/// the target is float — internal type-mapper bug.
pub fn arith_coerce_non_numeric_for_float(llvm_ty: impl std::fmt::Debug) -> String {
    format!(
        "arith coerce: non-numeric LLVM operand for float target: {:?}",
        llvm_ty
    )
}

/// Callee returned `void` while the HIR result type was non-Unit.
pub fn callee_void_but_non_unit(result_ty: impl std::fmt::Debug) -> String {
    format!(
        "callee returned void but HIR expected non-Unit result type {:?} \
         — sema should have rejected this call",
        result_ty
    )
}
