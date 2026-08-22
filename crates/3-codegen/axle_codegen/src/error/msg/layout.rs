//! Layout / id-table lookup misses — emitted when codegen asks
//! `type_mapper.user_type(id)` / `cg.functions[id]` / `cg.indices.class_defs[id]`
//! / `cg.state.bindings.locals[id]` / `cg.state.bindings.params[id]` for an entry sema
//! should have populated.
//!
//! Each factory carries an `id`-shaped argument so a missing-binding
//! diagnostic always points at a stable HIR identifier the
//! reader can `grep` for.

use axle_hir::{FunctionId, LocalId, MethodId, ParamId, TypeId};

/// `struct layout for TypeId(N) missing` — emitted wherever the
/// codegen needs a user type's struct layout but
/// `type_mapper.user_type(id)` returned `None` (sema should have
/// populated it earlier). Appears in allocation / mem /
/// assignment / decl_types.
pub fn struct_layout_missing(id: TypeId) -> String {
    format!("struct layout for TypeId({}) missing", id.0)
}

/// `unresolved user type TypeId(N)` — similar to [`struct_layout_missing`]
/// but with the "unresolved" wording the type mapper uses when it
/// is asked to map a reference to an unknown user type.
pub fn unresolved_user_type(id: TypeId) -> String {
    format!("unresolved user type TypeId({})", id.0)
}

/// `opaque struct for TypeId(N) not registered` — emitted by
/// `decl_types` when the set-body pass can't find the
/// pre-declared opaque struct for a class/struct.
pub fn opaque_struct_missing(kind: &str, id: TypeId) -> String {
    format!("opaque struct for {} TypeId({}) missing", kind, id.0)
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
        "offsetof on TypeId({}) resolved to slot {slot}, which the emitted struct has no element for",
        id.0
    )
}

/// `{ctx}: Local(N) not bound` — the LocalId lookup in
/// `ProgramCodegen::locals` missed. `ctx` names the path that tried
/// the lookup (`"lvalue"`, `"addr_of"`, `"load"`) so diagnostics
/// stay distinguishable in the IR dump.
pub fn local_not_bound(ctx: &str, id: LocalId) -> String {
    format!("{}: Local({}) not bound", ctx, id.0)
}

/// `{ctx}: Param(N) not bound` — same shape as
/// [`local_not_bound`] but for `ProgramCodegen::params`.
pub fn param_not_bound(ctx: &str, id: ParamId) -> String {
    format!("{}: Param({}) not bound", ctx, id.0)
}

/// `FunctionId(N) not registered` — `ProgramCodegen::functions`
/// lookup missed. Emitted by `resolve_function`.
pub fn function_not_registered(id: FunctionId) -> String {
    format!("FunctionId({}) not registered", id.0)
}

/// `class TypeId(N) not found` — the class referenced by a
/// method dispatch isn't present in `HirProgram::types`.
pub fn class_type_not_found(id: TypeId) -> String {
    format!("class TypeId({}) not found", id.0)
}

/// `TypeId(N) is not a class` — the resolved user type entry
/// isn't a `HirTypeDef::Class` even though a method call
/// required one.
pub fn type_id_not_class(id: TypeId) -> String {
    format!("TypeId({}) is not a class", id.0)
}

/// `MethodId(M) out of range on class TypeId(C)` — the method
/// index the caller asked for is past the class's methods vec.
pub fn method_out_of_range(method: MethodId, class: TypeId) -> String {
    format!(
        "MethodId({}) out of range on class TypeId({})",
        method.0, class.0
    )
}

/// A static array declares more elements than LLVM's `[N x T]` count
/// (a `u32`) can hold — over four billion elements, so the object is
/// larger than any target could allocate.
pub const ARRAY_ELEMENT_COUNT_OVERFLOW: &str =
    "static array element count exceeds LLVM's u32 array-type limit";

/// A union's storage array would need more than a `u32` element count —
/// a union wider than four gigabytes, which no target can lay out.
pub const UNION_STORAGE_TOO_LARGE: &str = "union storage size exceeds LLVM's u32 array-type limit";
