//! Naming and signature tables shared across the AST → HIR pipeline.
//!
//! Each pass can express its phase in its type signature: a pass
//! that only reads names takes `&IdTable`, a pass that consumes
//! layout info takes `&SignatureTable`, and the lowering pass that
//! mutates both uses `&mut NamingCache`.
//!
//! - [`IdTable`] — phase 1 output: top-level name → id maps. Filled
//!   by `passes::preregister_ids`, read-only afterwards.
//! - [`SignatureTable`] — phase 2 output: shape (field layout,
//!   method tables, class-vs-struct marker) keyed by `TypeId`.
//!   Filled by `passes::preregister_signatures` /
//!   `passes::lower_declarations`.
//! - [`NamingCache`] — façade combining both, threaded through
//!   `LowerCtx`. New code should consume the typed sub-tables
//!   directly.

use axle_hir::{FunctionId, GlobalId, HirType, MethodId, TypeId};
use std::collections::{HashMap, HashSet};

/// One record in a type's field layout.
#[derive(Debug, Clone)]
pub(crate) struct FieldLayoutEntry {
    pub name: String,
    pub ty: HirType,
    /// Captured from the AST `StructField.visibility` at registration
    /// time so `access::field_access` can enforce the `Private` /
    /// `Protected` rules.
    pub visibility: axle_ast::Visibility,
    /// `readonly` field — `lvalue::convert` rejects writes outside the
    /// owning class's constructor.
    pub is_readonly: bool,
}

/// One record in a class's method table.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MethodEntry {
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
/// A `frozen` flag is flipped by [`IdTable::freeze`] at the end of
/// the pre-passes. Every post-freeze insertion trips an
/// `assert!` (release **and** debug) so a regression that mutates
/// name → id after lowering starts fails loudly. Fields are
/// module-private to force callers through the typed setters
/// / lookups (`insert_*` / `lookup_*`).
#[derive(Default)]
pub(crate) struct IdTable {
    /// Top-level type name → `TypeId`. Populated by the pre-pass in
    /// `build_hir` so declaration order no longer matters.
    types_by_name: HashMap<String, TypeId>,
    /// Top-level function name → `FunctionId`. Same pre-pass as
    /// `types_by_name`.
    functions_by_name: HashMap<String, FunctionId>,
    /// Top-level `use`-bound name (either leaf or `as`-aliased) →
    /// original symbol name. `use std::io::println as log;`
    /// registers `"log" → "println"`; subsequent `log(…)` calls in
    /// `function_call` look up their target through this map before
    /// surfacing an undefined-variable diagnostic. Non-stdlib `use`
    /// targets stay opaque — they resolve to a placeholder
    /// `HirCallTarget::Import` at link time.
    imports_by_name: HashMap<String, String>,
    /// Rust-style module path imports — `use std::numeric::math;`
    /// registers the alias `math` mapped to the stdlib path prefix
    /// `"std/numeric/math"`. `use std;` registers `std → "std"` so
    /// `std::numeric::math::sqrt(...)` resolves to its function.
    ///
    /// Resolution flattens the `ScopedPath` chain at the call site
    /// (`a::b::c::name`) into a single qualified key
    /// (`"a::b::c::name"`) and looks that key up in
    /// `functions_by_name`. The qualified entries are pre-synthesised
    /// by `stdlib_class::synthesize_module_namespace` for every
    /// matching stdlib module function.
    module_aliases: HashMap<String, String>,
    /// Top-level `let x : T = …;` declarations — seeded as the
    /// `HirGlobal` entries get pushed to `HirProgram::globals`.
    /// Identifier resolution in nested scopes reads this map to
    /// emit `HirExprKind::Global(id)`. Value: `(GlobalId,
    /// declared_ty)`.
    globals_by_name: HashMap<String, (GlobalId, HirType)>,
    /// Mirror of `types_by_name`'s value set, indexed by `TypeId.0`,
    /// so [`Self::contains_type_id`] runs in O(1) instead of scanning
    /// every entry. Maintained in lockstep by [`Self::insert_type`] /
    /// [`Self::try_insert_type`] — the freeze guard ensures no other
    /// path adds entries after the pre-passes.
    type_ids: HashSet<u32>,
    /// Dedup index for synthesised cross-module stdlib bindings,
    /// keyed by the binding's **final FFI symbol** (its
    /// `@link_name`, or the owner-module mangling). Kept separate
    /// from `functions_by_name` on purpose: a `@link_name` binding's
    /// symbol is a bare libc/libm name (`"pow"`, `"sqrt"`) that must
    /// NOT enter the user-callable namespace — otherwise importing
    /// libm's `pow` (symbol `"pow"`) would shadow / collide with a
    /// same-module `fn pow`. Consulted by the free-function
    /// synthesiser so a symbol reached through several import names
    /// still maps to a single `FunctionId` (one extern in codegen).
    synth_ffi_symbols: HashMap<String, FunctionId>,
    /// Flipped by [`Self::freeze`] once the pre-passes have populated all
    /// four maps. The lower pass must not insert new name → id
    /// mappings; the [`Self::insert_function`] / [`Self::insert_type`]
    /// / … helpers `assert!` this flag stays `false`.
    frozen: bool,
}

impl IdTable {
    /// Freeze the table at the end of the pre-pass. Subsequent
    /// `insert_*` calls trip an `assert!` (release + debug),
    /// surfacing any post-freeze drift loudly.
    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }

    /// Guard fired by every typed inserter. `assert!` (not
    /// `debug_assert!`) so the freeze contract is enforced in
    /// release builds — every caller is internal to the sema
    /// pipeline (user input never reaches this guard), so the
    /// abort catches structural violations the regular
    /// diagnostic channel can't represent.
    fn assert_unfrozen(&self, what: &str) {
        assert!(
            !self.frozen,
            "IdTable mutated after freeze: {} (the pre-pass must \
             register every name before lowering)",
            what
        );
    }

    /// Insert `name → id` into `functions_by_name`, asserting the
    /// table is still unfrozen.
    pub(crate) fn insert_function(&mut self, name: String, id: FunctionId) {
        self.assert_unfrozen(&format!("insert_function({:?})", name));
        self.functions_by_name.insert(name, id);
    }

    /// Record `ffi_symbol → id` for a synthesised cross-module
    /// binding, so the same symbol reached through another import
    /// name reuses this `FunctionId`. Lives in a dedicated map
    /// (`synth_ffi_symbols`) rather than `functions_by_name` so a
    /// bare-libc symbol never pollutes the user-callable namespace.
    pub(crate) fn insert_synth_ffi(&mut self, ffi_symbol: String, id: FunctionId) {
        self.assert_unfrozen(&format!("insert_synth_ffi({:?})", ffi_symbol));
        self.synth_ffi_symbols.insert(ffi_symbol, id);
    }

    /// Look up a previously-synthesised binding by its FFI symbol.
    pub(crate) fn lookup_synth_ffi(&self, ffi_symbol: &str) -> Option<FunctionId> {
        self.synth_ffi_symbols.get(ffi_symbol).copied()
    }

    /// Insert `name → id` and return `true` when the name was
    /// already taken (so the caller can emit `E0003` without
    /// peeking at the underlying HashMap). Like
    /// [`Self::insert_function`], asserts the table is unfrozen.
    pub(crate) fn try_insert_function(&mut self, name: String, id: FunctionId) -> bool {
        self.assert_unfrozen(&format!("try_insert_function({:?})", name));
        self.functions_by_name.insert(name, id).is_some()
    }

    /// Insert `name → id` into `types_by_name`, asserting the
    /// table is still unfrozen.
    pub(crate) fn insert_type(&mut self, name: String, id: TypeId) {
        self.assert_unfrozen(&format!("insert_type({:?})", name));
        self.types_by_name.insert(name, id);
        self.type_ids.insert(id.0);
    }

    /// Insert `name → id` and return `true` when the name was
    /// already taken. Symmetric with [`Self::try_insert_function`].
    pub(crate) fn try_insert_type(&mut self, name: String, id: TypeId) -> bool {
        self.assert_unfrozen(&format!("try_insert_type({:?})", name));
        self.type_ids.insert(id.0);
        self.types_by_name.insert(name, id).is_some()
    }

    /// Insert `alias → original` into `imports_by_name`, asserting
    /// the table is still unfrozen.
    pub(crate) fn insert_import(&mut self, alias: String, original: String) {
        self.assert_unfrozen(&format!("insert_import({:?})", alias));
        self.imports_by_name.insert(alias, original);
    }

    /// Register a module-form `use` alias (`use std::numeric::math;` →
    /// `("math", "std/numeric/math")`). Asserts the table is unfrozen.
    pub(crate) fn insert_module_alias(&mut self, alias: String, prefix: String) {
        self.assert_unfrozen(&format!("insert_module_alias({:?})", alias));
        self.module_aliases.insert(alias, prefix);
    }

    /// Look up a module-form `use` alias. Returns the stdlib path
    /// prefix (e.g. `"std/numeric/math"`).
    pub(crate) fn lookup_module_alias(&self, alias: &str) -> Option<&str> {
        self.module_aliases.get(alias).map(String::as_str)
    }

    /// Insert `name → (id, ty)` into `globals_by_name`, asserting
    /// the table is still unfrozen.
    pub(crate) fn insert_global(&mut self, name: String, id: GlobalId, ty: HirType) {
        self.assert_unfrozen(&format!("insert_global({:?})", name));
        self.globals_by_name.insert(name, (id, ty));
    }

    /// Look up a top-level function by name. Replaces the
    /// `ctx.naming.ids.functions_by_name.get(name).copied()` pattern
    /// scattered across the lowering passes.
    pub(crate) fn lookup_function(&self, name: &str) -> Option<FunctionId> {
        self.functions_by_name.get(name).copied()
    }

    /// Look up a top-level type (struct / class / interface / enum /
    /// alias) by name.
    pub(crate) fn lookup_type(&self, name: &str) -> Option<TypeId> {
        self.types_by_name.get(name).copied()
    }

    /// Look up a `use`-bound name and return the original symbol it
    /// aliases (e.g. `use std::io::println as log;` →
    /// `lookup_import("log") == Some("println")`).
    pub(crate) fn lookup_import(&self, alias: &str) -> Option<&str> {
        self.imports_by_name.get(alias).map(String::as_str)
    }

    /// Look up a top-level global declaration. Returns its id and
    /// declared type without cloning.
    pub(crate) fn lookup_global(&self, name: &str) -> Option<(GlobalId, &HirType)> {
        self.globals_by_name.get(name).map(|(id, ty)| (*id, ty))
    }

    /// `true` if `id` is the type-id of any registered named type
    /// (struct / class / interface / enum / alias). Used by the
    /// field-visibility check (`access::is_field_visible_here`) to
    /// decide whether the owning class was declared in the same
    /// compilation unit.
    pub(crate) fn contains_type_id(&self, id: TypeId) -> bool {
        self.type_ids.contains(&id.0)
    }

    /// Look up `name` across **every** top-level identifier map and
    /// return the kind of pre-existing binding, if any.
    ///
    /// The four maps — `functions_by_name`,
    /// `types_by_name`, `globals_by_name`, `imports_by_name` —
    /// share a single namespace at the source level (`fn foo` and
    /// `let foo = …` and `use std::io::foo` can't all coexist).
    /// Funnel every collision check through this helper so the
    /// rule lives in one call site, not four repeated `contains_key`
    /// chains scattered across the pre-pass.
    pub(crate) fn is_name_taken(&self, name: &str) -> Option<ConflictKind> {
        if self.functions_by_name.contains_key(name) {
            Some(ConflictKind::Function)
        } else if self.types_by_name.contains_key(name) {
            Some(ConflictKind::Type)
        } else if self.globals_by_name.contains_key(name) {
            Some(ConflictKind::Global)
        } else if self.imports_by_name.contains_key(name) || self.module_aliases.contains_key(name)
        {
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
pub(crate) enum ConflictKind {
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
pub(crate) struct SignatureTable {
    /// Field layout for every struct / class TypeId. The entry's
    /// position in the Vec is its HIR `Field.index`.
    pub field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>,
    /// Method table for every class TypeId. Maps method name to
    /// the list of `(MethodId, FunctionId)` overloads — multiple
    /// entries when the class has overloaded methods (e.g.
    /// `Console.println(string)` and `Console.println(i32)`).
    /// The `MethodId` is the position in the class's method list;
    /// the `FunctionId` is where the body lives on
    /// `HirProgram.functions`.
    pub method_tables: HashMap<TypeId, HashMap<String, Vec<MethodEntry>>>,
    /// TypeIds that correspond to `class` declarations (as opposed
    /// to `struct`). Used by `resolve_type` to emit
    /// `HeapOwned(User(id))` instead of bare `User(id)` for named
    /// class types — classes are always reference types in Axle.
    pub class_type_ids: HashSet<TypeId>,
    /// Per-class declaration-order map : the i-th entry is the
    /// `FunctionId` reserved by `preregister_ids` for the i-th
    /// `ClassMember::Method` in source order. Consumed by
    /// `lower_decls::on_class` to write each overload's body to
    /// its own slot — the IdTable's `class::method` key can only
    /// hold one fid, so it collapses overloads onto the last
    /// declared. Without this side table, `Hasher.hash(i64)` and
    /// `Hasher.hash(i32)` both bodied into the same slot and
    /// every dispatch routed to whichever overload won the
    /// IdTable race.
    pub class_method_decl_fids: HashMap<TypeId, Vec<axle_hir::FunctionId>>,
}

impl SignatureTable {
    /// The overload list registered for `method` on `class`, or
    /// `None` when the class declares no method of that name. Callers
    /// walk the inheritance chain via [`axle_hir::HirProgram::base_chain`]
    /// and query each class in turn instead of indexing the nested
    /// maps inline.
    pub(crate) fn method_overloads(&self, class: TypeId, method: &str) -> Option<&[MethodEntry]> {
        self.method_tables
            .get(&class)?
            .get(method)
            .map(Vec::as_slice)
    }
}

/// Façade combining [`IdTable`] (phase 1) and [`SignatureTable`]
/// (phase 2) — kept so existing call sites that reach
/// `ctx.naming.<field>` continue to compile. New code should consume
/// `&IdTable` or `&SignatureTable` directly.
#[derive(Default)]
pub(crate) struct NamingCache {
    pub ids: IdTable,
    pub sigs: SignatureTable,
}

impl NamingCache {
    /// Resolve a named user type to its `HirType`, auto-wrapping
    /// classes (vs structs) in `HeapOwned` because Axle classes are
    /// reference types. Returns `None` when the name is unregistered
    /// — callers decide whether to emit `E0014` or fall back to
    /// `HirType::Error`.
    pub(crate) fn resolve_user_type(&self, name: &str) -> Option<HirType> {
        resolve_user_type_in(&self.ids, &self.sigs, name)
    }
}

/// Free-function version of [`NamingCache::resolve_user_type`] for
/// call sites that hold the sub-tables borrowed separately
/// (e.g. `types::ResolveCtx`).
pub(crate) fn resolve_user_type_in(
    ids: &IdTable,
    sigs: &SignatureTable,
    name: &str,
) -> Option<HirType> {
    ids.lookup_type(name).map(|id| {
        if sigs.class_type_ids.contains(&id) {
            HirType::HeapOwned(Box::new(HirType::User(id)))
        } else {
            HirType::User(id)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty `NamingCache` exposes empty sub-tables under both
    /// phases. Guards against silently repopulating fields when the
    /// structs evolve.
    #[test]
    fn naming_cache_default_is_empty() {
        let nc = NamingCache::default();
        assert!(nc.ids.types_by_name.is_empty());
        assert!(nc.ids.functions_by_name.is_empty());
        assert!(nc.ids.imports_by_name.is_empty());
        assert!(nc.ids.module_aliases.is_empty());
        assert!(nc.ids.globals_by_name.is_empty());
        assert!(nc.sigs.field_layouts.is_empty());
        assert!(nc.sigs.method_tables.is_empty());
        assert!(nc.sigs.class_type_ids.is_empty());
    }

    /// `IdTable` and `SignatureTable` must remain independently
    /// constructible — passes should be able to take one without
    /// the other.
    #[test]
    fn id_table_and_signature_table_are_default_constructible() {
        let _ = IdTable::default();
        let _ = SignatureTable::default();
    }

    /// Post-freeze mutation must trip `assert!` in **release** too —
    /// the contract is that no name → id mapping is added after the
    /// pre-passes. Regressions that bypass `insert_*` would break this,
    /// but the helpers themselves must catch the case.
    #[test]
    #[should_panic(expected = "IdTable mutated after freeze")]
    fn insert_function_after_freeze_panics() {
        let mut t = IdTable::default();
        t.freeze();
        t.insert_function("late".into(), FunctionId::new(0));
    }

    #[test]
    #[should_panic(expected = "IdTable mutated after freeze")]
    fn insert_type_after_freeze_panics() {
        let mut t = IdTable::default();
        t.freeze();
        t.insert_type("Late".into(), TypeId::new(0));
    }

    #[test]
    #[should_panic(expected = "IdTable mutated after freeze")]
    fn insert_import_after_freeze_panics() {
        let mut t = IdTable::default();
        t.freeze();
        t.insert_import("late".into(), "println".into());
    }

    #[test]
    #[should_panic(expected = "IdTable mutated after freeze")]
    fn insert_global_after_freeze_panics() {
        let mut t = IdTable::default();
        t.freeze();
        t.insert_global("LATE".into(), GlobalId::new(0), HirType::I32);
    }

    #[test]
    #[should_panic(expected = "IdTable mutated after freeze")]
    fn try_insert_function_after_freeze_panics() {
        let mut t = IdTable::default();
        t.freeze();
        let _ = t.try_insert_function("late".into(), FunctionId::new(0));
    }

    #[test]
    #[should_panic(expected = "IdTable mutated after freeze")]
    fn try_insert_type_after_freeze_panics() {
        let mut t = IdTable::default();
        t.freeze();
        let _ = t.try_insert_type("Late".into(), TypeId::new(0));
    }
}
