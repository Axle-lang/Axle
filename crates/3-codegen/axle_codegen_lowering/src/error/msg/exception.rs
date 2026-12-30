//! Diagnostics for the throw-and-catch, `?.` safe-access, scoped-enum-path and
//! diamond-merge lowerings. Each is a sema↔codegen drift, never a user error.

use std::fmt::{Debug, Display};

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::{FieldIndex, VariantIndex};

/// `throw` operand evaluated to a non-pointer LLVM value.
pub fn throw_operand_not_pointer(ty: impl Debug) -> String {
    format!(
        "throw operand is not a pointer — got {:?}; sema should have rejected this",
        ty
    )
}

/// A `catch x : T` clause whose type is not a class. Refused rather than
/// skipped, which would orphan the handler block in the CFG.
pub const CATCH_NON_CLASS_TYPE: &str =
    "catch clause's exception type is not a class — sema must reject this";

/// `match_any_id` received an empty id set, though `catch_closure` always
/// returns at least the `expected_id`.
pub const CATCH_CLOSURE_EMPTY: &str =
    "catch dispatch reached an empty id closure — catch_closure must return at least expected_id";

/// A `?.` whose field index names no field of the type it was resolved
/// against, though sema resolved it off that same declaration.
pub fn safe_field_unknown_field(origin: impl Debug, index: impl Display) -> String {
    format!(
        "safe field access resolved index {} on {:?}, which declares no such \
         field; sema resolved it against the same declaration",
        index, origin
    )
}

/// A `?.` receiver that lowered to a non-pointer value.
pub fn safe_field_receiver_not_pointer(llvm_ty: impl Debug) -> String {
    format!("safe_field expects a pointer receiver, got {:?}", llvm_ty)
}

/// Scoped path references a namespace that isn't an `enum` HIR type; only
/// enum variants lower as scoped paths.
pub fn scoped_path_not_enum(id: TypeId) -> String {
    format!(
        "ScopedPath namespace {:?} is not an enum (only enum \
         variants are supported as scoped paths)",
        id
    )
}

/// A scoped path naming a variant the enum does not declare.
pub fn scoped_path_unknown_variant(name: &str, id: TypeId) -> String {
    format!("ScopedPath variant `{}` not found on enum {:?}", name, id)
}

/// An enum's stamped backing type mapped to a non-integer value type, though
/// sema guarantees a signed integer backing.
pub fn enum_backing_not_int(id: TypeId) -> String {
    format!("enum {:?} backing did not map to an integer type", id)
}

/// A stamped `variant_index` outside the enum's variant list; unlike
/// `scoped_path_not_enum`, the enum is an enum.
pub fn enum_variant_index_oor(id: TypeId, idx: VariantIndex) -> String {
    format!("variant index {} out of range for enum {:?}", idx, id)
}

/// A payload field index outside the variant's declared fields, on the
/// destructure side.
pub fn enum_payload_field_index_oor(id: TypeId, idx: FieldIndex) -> String {
    format!("payload field index {} out of range for enum {:?}", idx, id)
}

/// The two branches of a ternary or if-expression produced different value
/// types, the symptom of a permissive sema path.
pub fn diamond_type_mismatch(then_ty: impl Debug, else_ty: impl Debug) -> String {
    format!(
        "diamond branches produced mismatched LLVM types: {:?} vs {:?}",
        then_ty, else_ty
    )
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;

    use super::*;

    /// The text a `throw` operand refusal carries, pinned so a rewording
    /// cannot quietly stop naming the operator that rejected the value.
    #[test]
    fn test_throw_operand_not_pointer_names_the_operator() {
        assert_eq!(
            throw_operand_not_pointer("i32"),
            "throw operand is not a pointer — got \"i32\"; sema should have rejected this"
        );
    }

    #[test]
    fn test_safe_field_unknown_field_names_the_index_and_the_type() {
        let msg = safe_field_unknown_field(7u32, 3);
        assert!(msg.contains("index 3"));
        assert!(msg.contains("7"));
    }

    #[test]
    fn test_safe_field_receiver_not_pointer_embeds_debug_type() {
        assert_eq!(
            safe_field_receiver_not_pointer("IntType"),
            "safe_field expects a pointer receiver, got \"IntType\""
        );
    }

    /// `safe_field_unknown_field` (the index against the declaration) and
    /// `safe_field_receiver_not_pointer` (the receiver's shape) diagnose two
    /// different drifts at two different `?.` lowering checkpoints — they must
    /// not collapse to the same wording, or a bug report cannot say which
    /// check fired.
    #[test]
    fn test_safe_field_lookup_and_receiver_messages_are_distinct() {
        assert_ne!(
            safe_field_unknown_field(7u32, 3),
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
        let variant_oor = enum_variant_index_oor(id, VariantIndex::new(3));
        let payload_oor = enum_payload_field_index_oor(id, FieldIndex::new(3));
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
            enum_variant_index_oor(TypeId::new(5), VariantIndex::new(9)),
            "variant index 9 out of range for enum TypeId(5)"
        );
    }

    #[test]
    fn test_enum_payload_field_index_oor_orders_index_then_id() {
        assert_eq!(
            enum_payload_field_index_oor(TypeId::new(5), FieldIndex::new(9)),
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
