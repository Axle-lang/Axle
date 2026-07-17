//! `throw` / `free` / `?.` / `Namespace::variant` / diamond-merge
//! diagnostics — failure modes around the throw-and-catch and
//! safe-access lowering paths.

use axle_hir::TypeId;

/// `throw` operand evaluated to a non-pointer LLVM value.
pub fn throw_operand_not_pointer(ty: impl std::fmt::Debug) -> String {
    format!(
        "throw operand is not a pointer — got {:?}; sema should have rejected this",
        ty
    )
}

/// `free` operand evaluated to a non-pointer LLVM value.
pub fn free_operand_not_pointer(ty: impl std::fmt::Debug) -> String {
    format!(
        "free operand is not a pointer — got {:?}; sema should have rejected this",
        ty
    )
}

/// A `catch x : T` clause's exception type is not a class — sema
/// should have rejected this before codegen. Surfaced loudly
/// because silently skipping the clause would leave its handler
/// basic block orphaned in the CFG (LLVM verifier reject).
pub const CATCH_NON_CLASS_TYPE: &str =
    "catch clause's exception type is not a class — sema must reject this";

/// `match_any_id` received an empty id set — `catch_closure` is
/// guaranteed to return at least the `expected_id`, so an empty set is
/// a sema↔codegen drift rather than a user error.
pub const CATCH_CLOSURE_EMPTY: &str =
    "catch dispatch reached an empty id closure — catch_closure must return at least expected_id";

/// `?.` safe-field operator applied to a non-pointer field
/// type. The runtime null guard requires a nullable pointer
/// receiver; primitive fields go through the normal `.` op.
pub fn safe_field_non_pointer(inner_llvm: impl std::fmt::Display) -> String {
    format!(
        "`?.` safe field access on non-pointer field type {} — wrap the \
         field in a reference (class / struct pointer) or use the \
         normal `.` operator with an explicit null check",
        inner_llvm
    )
}

/// `?.` safe-field receiver lowered to a non-pointer LLVM
/// value — sema should have caught this before codegen.
pub fn safe_field_receiver_not_pointer(llvm_ty: impl std::fmt::Debug) -> String {
    format!("safe_field expects a pointer receiver, got {:?}", llvm_ty)
}

/// Scoped path references a namespace that isn't an `enum` HIR
/// type. Associated-constant lowering is a follow-up.
pub fn scoped_path_not_enum(id: TypeId) -> String {
    format!(
        "ScopedPath namespace TypeId({}) is not an enum (only enum \
         variants are supported as scoped paths)",
        id.0
    )
}

/// Scoped path with a variant name that isn't in the enum's
/// variants list — sema should have rejected this.
pub fn scoped_path_unknown_variant(name: &str, id: TypeId) -> String {
    format!(
        "ScopedPath variant `{}` not found on enum TypeId({})",
        name, id.0
    )
}

/// An enum's stamped backing type mapped to a non-integer LLVM type —
/// sema guarantees a signed integer backing, so this is a sema↔codegen
/// drift, not a user error.
pub fn enum_backing_not_int(id: TypeId) -> String {
    format!(
        "enum TypeId({}) backing did not map to an integer type",
        id.0
    )
}

/// A sema-stamped `variant_index` fell outside the enum's variant
/// list — the enum *is* an enum (unlike `scoped_path_not_enum`), but
/// the index is out of range, a sema↔codegen drift.
pub fn enum_variant_index_oor(id: TypeId, idx: u32) -> String {
    format!(
        "variant index {} out of range for enum TypeId({})",
        idx, id.0
    )
}

/// A variant's payload field index fell outside the variant's declared
/// field list — sema↔codegen drift on the destructure side.
pub fn enum_payload_field_index_oor(id: TypeId, idx: u32) -> String {
    format!(
        "payload field index {} out of range for enum TypeId({})",
        idx, id.0
    )
}

/// The two branches of a ternary/if-expr produced different
/// LLVM types — symptom of a permissive sema path.
pub fn diamond_type_mismatch(
    then_ty: impl std::fmt::Debug,
    else_ty: impl std::fmt::Debug,
) -> String {
    format!(
        "diamond branches produced mismatched LLVM types: {:?} vs {:?}",
        then_ty, else_ty
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::TypeId;

    /// [`throw_operand_not_pointer`] and [`free_operand_not_pointer`]
    /// are near-identical factories (same body shape, one word
    /// different) — exactly the copy-paste hazard where fixing one
    /// operator's message and forgetting the other leaves a stale
    /// "throw" mention inside a `free` diagnostic. Lock both texts and
    /// that they stay distinct.
    #[test]
    fn test_throw_and_free_operand_not_pointer_are_distinct() {
        let throw_msg = throw_operand_not_pointer("i32");
        let free_msg = free_operand_not_pointer("i32");
        assert!(throw_msg.contains("throw operand"));
        assert!(free_msg.contains("free operand"));
        assert_ne!(throw_msg, free_msg);
        assert_eq!(
            throw_msg,
            "throw operand is not a pointer — got \"i32\"; sema should have rejected this"
        );
    }

    #[test]
    fn test_safe_field_non_pointer_embeds_the_type() {
        let msg = safe_field_non_pointer("i32");
        assert!(msg.contains("i32"));
        assert!(msg.starts_with("`?.` safe field access on non-pointer field type i32"));
    }

    #[test]
    fn test_safe_field_receiver_not_pointer_embeds_debug_type() {
        assert_eq!(
            safe_field_receiver_not_pointer("IntType"),
            "safe_field expects a pointer receiver, got \"IntType\""
        );
    }

    /// `safe_field_non_pointer` (the field's inner type) and
    /// `safe_field_receiver_not_pointer` (the receiver's type) diagnose
    /// two different values at two different `?.` lowering checkpoints
    /// — they must not collapse to the same wording even when fed the
    /// "same" type text, or a bug report can't tell which check fired.
    #[test]
    fn test_safe_field_inner_and_receiver_messages_are_distinct() {
        assert_ne!(
            safe_field_non_pointer("i32"),
            safe_field_receiver_not_pointer("i32")
        );
    }

    /// [`scoped_path_not_enum`] / [`scoped_path_unknown_variant`] /
    /// [`enum_variant_index_oor`] / [`enum_payload_field_index_oor`] all
    /// describe a broken `TypeId(N)`-keyed enum lookup at four different
    /// checkpoints (namespace isn't an enum / variant name unknown /
    /// tag index oob / payload field index oob). Distinctness matters
    /// here specifically: any two colliding would misdirect debugging
    /// toward the wrong lowering stage.
    #[test]
    fn test_enum_lookup_failure_messages_are_pairwise_distinct() {
        let id = TypeId::new(7);
        let not_enum = scoped_path_not_enum(id);
        let unknown_variant = scoped_path_unknown_variant("Blue", id);
        let variant_oor = enum_variant_index_oor(id, 3);
        let payload_oor = enum_payload_field_index_oor(id, 3);
        let all = [
            not_enum.clone(),
            unknown_variant.clone(),
            variant_oor.clone(),
            payload_oor.clone(),
        ];
        for i in 0..all.len() {
            for j in (i + 1)..all.len() {
                assert_ne!(all[i], all[j], "messages at indices {i} and {j} collided");
            }
        }
        // Each must actually embed the `TypeId`'s numeric payload (7),
        // not just a placeholder — an argument-order bug that dropped
        // the id would still pass a bare `contains("TypeId")` check.
        assert!(not_enum.contains("TypeId(7)"));
        assert!(unknown_variant.contains("TypeId(7)") && unknown_variant.contains("Blue"));
        assert!(variant_oor.contains("TypeId(7)") && variant_oor.contains('3'));
        assert!(payload_oor.contains("TypeId(7)") && payload_oor.contains('3'));
    }

    /// `scoped_path_unknown_variant(name, id)` — argument order matters:
    /// swapping `name`/`id` would embed the variant name where the
    /// numeric id belongs.
    #[test]
    fn test_scoped_path_unknown_variant_orders_name_then_id() {
        assert_eq!(
            scoped_path_unknown_variant("Blue", TypeId::new(7)),
            "ScopedPath variant `Blue` not found on enum TypeId(7)"
        );
    }

    #[test]
    fn test_enum_backing_not_int_embeds_id() {
        assert_eq!(
            enum_backing_not_int(TypeId::new(2)),
            "enum TypeId(2) backing did not map to an integer type"
        );
    }

    /// `enum_variant_index_oor(id, idx)` and
    /// `enum_payload_field_index_oor(id, idx)` share the exact
    /// `(TypeId, u32)` argument shape — pin each one's argument order
    /// (index before/after the id text) independently so a transposed
    /// call is caught even though both factories compile fine either
    /// way (both args coerce to `Display`/positional `format!` slots).
    #[test]
    fn test_enum_variant_index_oor_orders_index_then_id() {
        assert_eq!(
            enum_variant_index_oor(TypeId::new(5), 9),
            "variant index 9 out of range for enum TypeId(5)"
        );
    }

    #[test]
    fn test_enum_payload_field_index_oor_orders_index_then_id() {
        assert_eq!(
            enum_payload_field_index_oor(TypeId::new(5), 9),
            "payload field index 9 out of range for enum TypeId(5)"
        );
    }

    #[test]
    fn test_diamond_type_mismatch_orders_then_before_else() {
        let msg = diamond_type_mismatch("IntType", "FloatType");
        assert_eq!(
            msg,
            "diamond branches produced mismatched LLVM types: \"IntType\" vs \"FloatType\""
        );
    }

    #[test]
    fn test_catch_non_class_type_and_catch_closure_empty_are_distinct() {
        assert_ne!(CATCH_NON_CLASS_TYPE, CATCH_CLOSURE_EMPTY);
        assert!(CATCH_NON_CLASS_TYPE.contains("not a class"));
        assert!(CATCH_CLOSURE_EMPTY.contains("empty id closure"));
    }
}
