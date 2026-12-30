//! Layout / id-table lookup misses — emitted when codegen asks
//! `type_mapper.user_type(id)` / `cg.mcg.function(id)` / `cg.indices.class_defs[id]`
//! / `cg.state.bindings.locals[id]` / `cg.state.bindings.params[id]` for an entry sema
//! should have populated.
//!
//! Each factory carries an `id`-shaped argument so a missing-binding
//! diagnostic always points at a stable HIR identifier the
//! reader can `grep` for.

use axle_hir_core::ids::{FunctionId, LocalId, MethodId, ParamId, TypeId};

/// `struct layout for TypeId(N) missing` — emitted wherever the codegen needs a
/// user type's struct layout but `type_mapper.user_type(id)` returned `None`
/// (sema should have populated it earlier).
///
/// Appears in allocation / mem / assignment / decl_types.
pub fn struct_layout_missing(id: TypeId) -> String {
    format!("struct layout for {:?} missing", id)
}

/// `unresolved user type TypeId(N)` — similar to [`struct_layout_missing`]
/// but with the "unresolved" wording the type mapper uses when it
/// is asked to map a reference to an unknown user type.
pub fn unresolved_user_type(id: TypeId) -> String {
    format!("unresolved user type {:?}", id)
}

/// `opaque struct for TypeId(N) not registered` — emitted by
/// `decl_types` when the set-body pass can't find the
/// pre-declared opaque struct for a class/struct.
pub fn opaque_struct_missing(kind: &str, id: TypeId) -> String {
    format!("opaque struct for {} {:?} missing", kind, id)
}

/// `offsetof` reached codegen naming something that is not a user record.
/// Sema resolves the field name against a declared type, so this is an
/// internal error: the node was built with a type its field index cannot
/// belong to.
pub fn layout_query_field_of_non_record() -> String {
    "offsetof names a field of a type that has none".to_string()
}

/// The physical slot an `offsetof` translated to is past the end of the
/// emitted struct — the permutation and the body disagree on how many
/// fields the record has.
pub fn layout_query_slot_out_of_range(id: TypeId, slot: u32) -> String {
    format!(
        "offsetof on {:?} resolved to slot {slot}, which the emitted struct has no element for",
        id
    )
}

/// `{ctx}: Local(N) not bound` — the LocalId lookup in
/// `ProgramCodegen::locals` missed. `ctx` names the path that tried
/// the lookup (`"lvalue"`, `"addr_of"`, `"load"`) so diagnostics
/// stay distinguishable in the IR dump.
pub fn local_not_bound(ctx: &str, id: LocalId) -> String {
    format!("{}: Local({}) not bound", ctx, id)
}

/// `{ctx}: Param(N) not bound` — same shape as
/// [`local_not_bound`] but for `ProgramCodegen::params`.
pub fn param_not_bound(ctx: &str, id: ParamId) -> String {
    format!("{}: Param({}) not bound", ctx, id)
}

/// `FunctionId(N) not registered` — `ProgramCodegen::functions`
/// lookup missed. Emitted by `resolve_function`.
pub fn function_not_registered(id: FunctionId) -> String {
    format!("{:?} not registered", id)
}

/// `class TypeId(N) not found` — the class referenced by a
/// method dispatch isn't present in `HirProgram::types`.
pub fn class_type_not_found(id: TypeId) -> String {
    format!("class {:?} not found", id)
}

/// `TypeId(N) is not a class` — the resolved user type entry
/// isn't a `HirTypeDef::Class` even though a method call
/// required one.
pub fn type_id_not_class(id: TypeId) -> String {
    format!("{:?} is not a class", id)
}

/// `MethodId(M) out of range on class TypeId(C)` — the method
/// index the caller asked for is past the class's methods vec.
pub fn method_out_of_range(method: MethodId, class: TypeId) -> String {
    format!("{:?} out of range on class {:?}", method, class)
}

/// A union's storage array would need more than a `u32` element count —
/// a union wider than four gigabytes, which no target can lay out.
pub const UNION_STORAGE_TOO_LARGE: &str = "union storage size exceeds LLVM's u32 array-type limit";

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, LocalId, ParamId, TypeId};

    use super::*;

    /// The lookup context leads and the id follows, so the reader learns which
    /// path missed before which binding it was looking for.
    #[test]
    fn test_local_and_param_not_bound_put_the_context_before_the_id() {
        assert_eq!(
            local_not_bound("load", LocalId::new(4)),
            "load: Local(4) not bound"
        );
        assert_eq!(
            param_not_bound("lvalue", ParamId::new(2)),
            "lvalue: Param(2) not bound"
        );
    }

    /// The kind of record that is missing comes before the id, which is the
    /// only part of the message that tells a missing struct from a missing
    /// class.
    #[test]
    fn test_opaque_struct_missing_names_the_kind_before_the_id() {
        assert_eq!(
            opaque_struct_missing("class", TypeId::new(2)),
            "opaque struct for class TypeId(2) missing"
        );
    }

    /// An `offsetof` that resolved past the emitted struct names both the type
    /// and the slot, since the two disagree and either one locates the drift.
    #[test]
    fn test_layout_query_slot_out_of_range_names_the_type_and_the_slot() {
        let text = layout_query_slot_out_of_range(TypeId::new(3), 9);
        assert!(text.contains("TypeId(3)"), "got: {text}");
        assert!(text.contains("slot 9"), "got: {text}");
    }

    /// Each id-keyed lookup miss renders its own id in the documented shape, so
    /// the message can be grepped for in the HIR dump.
    #[test]
    fn test_id_lookup_misses_render_their_id_in_the_documented_shape() {
        assert_eq!(
            function_not_registered(FunctionId::new(6)),
            "FunctionId(6) not registered"
        );
        assert_eq!(
            class_type_not_found(TypeId::new(8)),
            "class TypeId(8) not found"
        );
        assert_eq!(
            type_id_not_class(TypeId::new(1)),
            "TypeId(1) is not a class"
        );
    }

    /// A missing struct layout renders the type id in the same `TypeId(N)` form
    /// every other lookup miss uses, and an unresolved user type shares that
    /// shape with a different wording.
    #[test]
    fn test_struct_layout_and_unresolved_user_type_differ_only_in_wording() {
        assert_eq!(
            struct_layout_missing(TypeId::new(12)),
            "struct layout for TypeId(12) missing"
        );
        assert_eq!(
            unresolved_user_type(TypeId::new(12)),
            "unresolved user type TypeId(12)"
        );
    }
}
