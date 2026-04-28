//! Naming and signature tables shared across the AST → HIR pipeline.
//!
//! Audit Wave 2.2 lifted these out of `ctx.rs` so a future caller
//! can express its phase in its type signature: a pass that only
//! reads names takes `&IdTable`, a pass that consumes layout info
//! takes `&SignatureTable`, and the lowering pass that mutates
//! both can keep using `&mut NamingCache`. Splitting the structs
//! away from `SemaCtx` is the prerequisite for the upcoming
//! `LowerCtx<'p>` rework (W2.3).
//!
//! - [`IdTable`] — phase 1 output: top-level name → id maps. Filled
//!   by `passes::preregister_ids`, read-only afterwards.
//! - [`SignatureTable`] — phase 2 output: shape (field layout,
//!   method tables, class-vs-struct marker) keyed by `TypeId`.
//!   Filled by `passes::preregister_signatures` /
//!   `passes::lower_declarations`.
//! - [`NamingCache`] — façade combining both, threaded through
//!   `SemaCtx` while ~80 call sites still reach
//!   `ctx.naming.<field>`. New code should consume the typed
//!   sub-tables directly.

use axle_hir::{FunctionId, GlobalId, HirType, MethodId, TypeId};
use std::collections::{HashMap, HashSet};

/// One record in a type's field layout.
#[derive(Debug, Clone)]
pub struct FieldLayoutEntry {
    pub name: String,
    pub ty: HirType,
    /// Captured from the AST `StructField.visibility` at registration
    /// time so `access::field_access` can enforce the `Private` /
    /// `Protected` rules.
    pub visibility: axle_ast::Visibility,
}

/// One record in a class's method table.
#[derive(Debug, Clone, Copy)]
pub struct MethodEntry {
    pub method: MethodId,
    pub function: FunctionId,
}

/// Phase-1 output: maps every top-level *name* to its identifier.
///
/// Filled exactly once by `passes::preregister_ids` and treated as
/// read-only afterwards. The four maps answer: "does this name
/// exist, and what id does it resolve to?". They never grow once
/// the pre-pass returns.
#[derive(Default)]
pub struct IdTable {
    /// Top-level type name → `TypeId`. Populated by the pre-pass in
    /// `build_hir` so declaration order no longer matters.
    pub types_by_name: HashMap<String, TypeId>,
    /// Top-level function name → `FunctionId`. Same pre-pass as
    /// `types_by_name`.
    pub functions_by_name: HashMap<String, FunctionId>,
    /// Top-level `use`-bound name (either leaf or `as`-aliased) →
    /// original symbol name. `use std::io::println as log;`
    /// registers `"log" → "println"`; subsequent `log(…)` calls in
    /// `function_call` look up their target through this map before
    /// surfacing an undefined-variable diagnostic. Non-stdlib `use`
    /// targets stay opaque — they resolve to a placeholder
    /// `HirCallTarget::Import` at link time.
    pub imports_by_name: HashMap<String, String>,
    /// Top-level `let x : T = …;` declarations — seeded as the
    /// `HirGlobal` entries get pushed to `HirProgram::globals`.
    /// Identifier resolution in nested scopes reads this map to
    /// emit `HirExprKind::Global(id)`. Value: `(GlobalId,
    /// declared_ty)`.
    pub globals_by_name: HashMap<String, (GlobalId, HirType)>,
}

/// Phase-2 output: shape information for every type and function
/// reachable in the program.
///
/// Filled incrementally as `passes::lower_declarations` walks each
/// declaration, and consumed by the expression-level type checks
/// in `hir_builder/expr/`.
#[derive(Default)]
pub struct SignatureTable {
    /// Field layout for every struct / class TypeId. The entry's
    /// position in the Vec is its HIR `Field.index`.
    pub field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>,
    /// Method table for every class TypeId. Maps method name to
    /// the pair `(MethodId, FunctionId)` — the `MethodId` is the
    /// position in the class's method list; the `FunctionId` is
    /// where the body lives on `HirProgram.functions`.
    pub method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>,
    /// TypeIds that correspond to `class` declarations (as opposed
    /// to `struct`). Used by `resolve_type` to emit
    /// `HeapOwned(User(id))` instead of bare `User(id)` for named
    /// class types — classes are always reference types in Axle.
    pub class_type_ids: HashSet<TypeId>,
}

/// Façade combining [`IdTable`] (phase 1) and [`SignatureTable`]
/// (phase 2) — kept temporarily so the existing call sites that
/// reach `ctx.naming.<field>` continue to compile while audit
/// Wave 2 finishes splitting the contexts. New code should consume
/// `&IdTable` or `&SignatureTable` directly.
#[derive(Default)]
pub struct NamingCache {
    pub ids: IdTable,
    pub sigs: SignatureTable,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// W2.2 invariant: an empty `NamingCache` exposes empty
    /// sub-tables under both phases. Guards against silently
    /// repopulating fields when the structs evolve.
    #[test]
    fn naming_cache_default_is_empty() {
        let nc = NamingCache::default();
        assert!(nc.ids.types_by_name.is_empty());
        assert!(nc.ids.functions_by_name.is_empty());
        assert!(nc.ids.imports_by_name.is_empty());
        assert!(nc.ids.globals_by_name.is_empty());
        assert!(nc.sigs.field_layouts.is_empty());
        assert!(nc.sigs.method_tables.is_empty());
        assert!(nc.sigs.class_type_ids.is_empty());
    }

    /// `IdTable` and `SignatureTable` must remain independently
    /// constructible — passes should be able to take one without
    /// the other once the audit's W2.3 (`LowerCtx<'p>`) lands.
    #[test]
    fn id_table_and_signature_table_are_default_constructible() {
        let _ = IdTable::default();
        let _ = SignatureTable::default();
    }
}
