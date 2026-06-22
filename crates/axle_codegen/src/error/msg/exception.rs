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

/// `if-expression <name>-branch produced a value but no exit block`
/// — sema/codegen bug surfaced as Internal, used by both branches
/// of an if/ternary diamond.
pub fn diamond_branch_without_exit(branch_name: &str) -> String {
    format!(
        "if-expression {}-branch produced a value but no exit block",
        branch_name
    )
}
