//! Cast / coercion / category-mismatch diagnostics.

use std::fmt::Debug;

use axle_codegen_llvm_kernel::types::Repr;

/// `Reinterpret` only makes sense between same-LLVM-category
/// values (int↔int, float↔float, ptr↔ptr). Any other shape is a
/// sema bug — the type checker should have routed to
/// `IntToFloat` / `FloatToInt` / `Upcast` / `Downcast` instead.
///
/// Refusing here surfaces the bug loudly instead of producing
/// IR with mismatched value/type categories that the LLVM
/// verifier rejects (or worse, silently UB).
pub fn reinterpret_type_mismatch(got: Repr<'_>, expected: Repr<'_>) -> String {
    format!(
        "Reinterpret cast across incompatible LLVM categories: \
         got {got}, expected {expected}. This is a sema bug — \
         reinterpret requires same-category operands. \
         Use IntToFloat / FloatToInt / Upcast / Downcast for \
         cross-category conversions."
    )
}

/// `parent as Child` needs a runtime type check — reading child
/// fields through a parent pointer would land at offsets that
/// don't exist in the parent layout. A checked downcast (tag slot, typeinfo
/// globals, a thrown `ClassCastException`) is not lowered, so it is refused.
pub const DOWNCAST_NEEDS_RTTI: &str = "downcast (parent -> child) requires a runtime type check; \
     a checked downcast (TypeId tag slot + typeinfo globals + ClassCastException throw) \
     is not supported. Use an `is` check or a tagged enum instead.";

/// Callee returned `void` while the HIR result type was non-Unit.
pub fn callee_void_but_non_unit(result_ty: impl Debug) -> String {
    format!(
        "callee returned void but HIR expected non-Unit result type {:?} \
         — sema should have rejected this call",
        result_ty
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The void-callee refusal renders the expected HIR type in its debug form
    /// and blames sema, because a void callee for a value-typed call is a
    /// front-end disagreement, not a user error to be reported as one.
    #[test]
    fn test_callee_void_but_non_unit_renders_the_type_and_blames_sema() {
        let text = callee_void_but_non_unit(7u8);
        assert!(
            text.contains("non-Unit result type 7 "),
            "the expected type must follow the wording; got: {text}"
        );
        assert!(text.contains("sema should have rejected"), "got: {text}");
    }
}
