//! Naming and signature tables shared across the AST → HIR pipeline.
//!
//! Audit Wave 2.2 lifted these out of `ctx.rs` so a future caller
//! can express its phase in its type signature: a pass that only
//! reads names takes `&IdTable`, a pass that consumes layout info
//! takes `&SignatureTable`, and the lowering pass that mutates
//! both can keep using `&mut NamingCache`. Splitting the structs
//! away from `LowerCtx` is the prerequisite for the upcoming
//! `LowerCtx<'p>` rework (W2.3).
//!
//! - [`IdTable`] — phase 1 output: top-level name → id maps. Filled
//!   by `passes::preregister_ids`, read-only afterwards.
//! - [`SignatureTable`] — phase 2 output: shape (field layout,
//!   method tables, class-vs-struct marker) keyed by `TypeId`.
//!   Filled by `passes::preregister_signatures` /
//!   `passes::lower_declarations`.
//! - [`NamingCache`] — façade combining both, threaded through
//!   `LowerCtx` while ~80 call sites still reach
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
///
/// Audit Wave 2.6 introduces a `frozen` flag flipped by
/// [`IdTable::freeze`] at the end of the pre-pass. Insertion
/// helpers (`insert_function`, `insert_type`, …) `debug_assert!`
/// the table is unfrozen so a regression that mutates name → id
/// after the lower pass starts panics in dev / test builds. The
/// raw fields stay `pub` for now — full migration to the helpers
/// is W2.4/W2.5 territory.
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
    /// Audit W2.6: flipped by [`Self::freeze`] once the pre-pass
    /// has populated all four maps. The lower pass must not insert
    /// new name → id mappings; the [`Self::insert_function`] /
    /// [`Self::insert_type`] / … helpers `debug_assert!` this
    /// flag stays `false`.
    frozen: bool,
}

impl IdTable {
    /// Freeze the table at the end of the pre-pass. Subsequent
    /// `insert_*` calls trip a `debug_assert!`, surfacing any
    /// post-freeze drift in test / dev builds.
    pub fn freeze(&mut self) {
        self.frozen = true;
    }

    /// `true` once [`Self::freeze`] has been called.
    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    /// Internal helper used by every typed inserter. Bare
    /// `pub` fields can still be mutated directly — the migration
    /// to typed helpers is tracked as W2.4/W2.5.
    fn assert_unfrozen(&self, what: &str) {
        debug_assert!(
            !self.frozen,
            "IdTable mutated after freeze: {} (audit W2.6 — \
             pre-pass must register every name before lowering)",
            what
        );
    }

    /// Insert `name → id` into `functions_by_name`, asserting the
    /// table is still unfrozen.
    pub fn insert_function(&mut self, name: String, id: FunctionId) {
        self.assert_unfrozen(&format!("insert_function({:?})", name));
        self.functions_by_name.insert(name, id);
    }

    /// Insert `name → id` into `types_by_name`, asserting the
    /// table is still unfrozen.
    pub fn insert_type(&mut self, name: String, id: TypeId) {
        self.assert_unfrozen(&format!("insert_type({:?})", name));
        self.types_by_name.insert(name, id);
    }

    /// Insert `alias → original` into `imports_by_name`, asserting
    /// the table is still unfrozen.
    pub fn insert_import(&mut self, alias: String, original: String) {
        self.assert_unfrozen(&format!("insert_import({:?})", alias));
        self.imports_by_name.insert(alias, original);
    }

    /// Insert `name → (id, ty)` into `globals_by_name`, asserting
    /// the table is still unfrozen.
    pub fn insert_global(&mut self, name: String, id: GlobalId, ty: HirType) {
        self.assert_unfrozen(&format!("insert_global({:?})", name));
        self.globals_by_name.insert(name, (id, ty));
    }

    /// Look up a top-level function by name. Replaces the
    /// `ctx.naming.ids.functions_by_name.get(name).copied()` pattern
    /// scattered across the lowering passes.
    pub fn lookup_function(&self, name: &str) -> Option<FunctionId> {
        self.functions_by_name.get(name).copied()
    }

    /// Look up a top-level type (struct / class / interface / enum /
    /// alias) by name.
    pub fn lookup_type(&self, name: &str) -> Option<TypeId> {
        self.types_by_name.get(name).copied()
    }

    /// Look up a `use`-bound name and return the original symbol it
    /// aliases (e.g. `use std::io::println as log;` →
    /// `lookup_import("log") == Some("println")`).
    pub fn lookup_import(&self, alias: &str) -> Option<&str> {
        self.imports_by_name.get(alias).map(String::as_str)
    }

    /// Look up a top-level global declaration. Returns its id and
    /// declared type without cloning.
    pub fn lookup_global(&self, name: &str) -> Option<(GlobalId, &HirType)> {
        self.globals_by_name.get(name).map(|(id, ty)| (*id, ty))
    }

    /// Look up `name` across **every** top-level identifier map and
    /// return the kind of pre-existing binding, if any.
    ///
    /// Audit S-10 / D-02: the four maps —
    /// `functions_by_name`, `types_by_name`, `globals_by_name`,
    /// `imports_by_name` — share a single namespace at the source
    /// level (`fn foo` and `let foo = …` and `use std::io::foo`
    /// can't all coexist). `register_import_binding` used to check
    /// only two of them, letting `let foo = 0; use std::io::foo;`
    /// silently shadow the global. Funnel every collision check
    /// through this helper so the rule is one call site, not four
    /// repeated `contains_key` chains scattered across the
    /// pre-pass.
    pub fn is_name_taken(&self, name: &str) -> Option<ConflictKind> {
        if self.functions_by_name.contains_key(name) {
            Some(ConflictKind::Function)
        } else if self.types_by_name.contains_key(name) {
            Some(ConflictKind::Type)
        } else if self.globals_by_name.contains_key(name) {
            Some(ConflictKind::Global)
        } else if self.imports_by_name.contains_key(name) {
            Some(ConflictKind::Import)
        } else {
            None
        }
    }
}

/// Categorises an existing binding that conflicts with a new top-level
/// declaration. Returned by [`IdTable::is_name_taken`] so the caller
/// can decide whether to emit `E0003` (duplicate declaration) or
/// `E0004` (use-alias clash) — today both surface as a single
/// `SemanticError::duplicate_declaration`, but the categorisation
/// gives the future diagnostic split a typed handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    Function,
    Type,
    Global,
    Import,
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

impl SignatureTable {
    /// Read-only access to a type's field layout. Returns the slice
    /// directly so callers don't need to clone the `Vec` for the
    /// common "iterate fields" use case.
    pub fn layout_of(&self, id: TypeId) -> Option<&[FieldLayoutEntry]> {
        self.field_layouts.get(&id).map(Vec::as_slice)
    }

    /// `true` when `id` was registered as a `class` (vs `struct`).
    pub fn is_class(&self, id: TypeId) -> bool {
        self.class_type_ids.contains(&id)
    }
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
