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
/// The five top-level name → id maps, grouped so the table can hold a
/// shared `base` (stdlib / prelude) and a per-crate `local` view without
/// duplicating six fields twice. A bare `lookup_*` probes `local` then
/// `base`, so intra-crate resolution stays O(1) and the single live
/// `local` *is* the current crate's namespace.
#[derive(Default)]
struct NameMaps {
    /// Top-level type name → `TypeId`.
    types_by_name: HashMap<String, TypeId>,
    /// Top-level function name → `FunctionId`.
    functions_by_name: HashMap<String, FunctionId>,
    /// `use`-bound name (leaf or `as`-aliased) → original symbol name.
    imports_by_name: HashMap<String, String>,
    /// Module-form `use` alias → stdlib path prefix (`"std/numeric/math"`).
    module_aliases: HashMap<String, String>,
    /// Top-level `let`/`const` global → `(GlobalId, declared_ty)`.
    globals_by_name: HashMap<String, (GlobalId, HirType)>,
    /// Mirror of `types_by_name`'s value set for O(1) `contains_type_id`.
    type_ids: HashSet<u32>,
}

/// Phase-1 output: maps every top-level *name* to its identifier.
///
/// Holds two views: `base` (stdlib / prelude symbols, shared across every
/// crate of a workspace build and never cleared) and `local` (the crate
/// currently being lowered — cleared between crates by
/// [`Self::snapshot_and_clear`] so two crates' identically-named items
/// never collide). A single-crate build leaves `base` empty and keeps
/// everything in `local`, so its behaviour is byte-for-byte the legacy
/// flat table. Every `lookup_*` probes `local` then `base`; collision
/// checks consult both.
///
/// A `frozen` flag is flipped by [`IdTable::freeze`] at the end of the
/// pre-passes; every post-freeze insertion trips an `assert!`.
#[derive(Default)]
pub(crate) struct IdTable {
    /// Stdlib / prelude names — shared across crates, never cleared.
    base: NameMaps,
    /// The current crate's user names — archived and cleared between
    /// crates so a sibling crate starts with a fresh namespace.
    local: NameMaps,
    /// When set, `insert_*` target [`Self::base`] (stdlib synthesis);
    /// otherwise [`Self::local`] (user pre-registration). Default
    /// `false`, so the single-crate path keeps everything in `local`.
    registering_base: bool,
    /// Dedup index for synthesised cross-module stdlib bindings, keyed by
    /// the binding's final FFI symbol (its `@link_name`, or the
    /// owner-module mangling). Kept separate from `functions_by_name` so
    /// a bare libc/libm symbol never enters the user-callable namespace.
    /// Shared across crates (stdlib is one set of externs).
    synth_ffi_symbols: HashMap<String, FunctionId>,
    /// Flipped by [`Self::freeze`] once the pre-passes have populated the
    /// maps. The lower pass must not insert new name → id mappings; the
    /// `insert_*` helpers `assert!` this flag stays `false`.
    frozen: bool,
}

impl IdTable {
    /// Freeze the table at the end of the pre-pass. Subsequent
    /// `insert_*` calls trip an `assert!` (release + debug),
    /// surfacing any post-freeze drift loudly.
    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }

    /// Route subsequent `insert_*` calls into the shared `base` view
    /// (stdlib / prelude synthesis) or back into the per-crate `local`
    /// view. The workspace pipeline sets this around its synthesis phase;
    /// the single-crate path never flips it, so everything stays in
    /// `local`.
    pub(crate) fn set_registering_base(&mut self, base: bool) {
        self.registering_base = base;
    }

    /// Discard the current crate's `local` view so the next crate's
    /// pre-pass starts from an empty namespace (its bare names can't
    /// collide with this crate's). The shared `base` view is untouched.
    pub(crate) fn clear_crate_view(&mut self) {
        self.local = NameMaps::default();
    }

    /// The map `insert_*` writes to, per [`Self::registering_base`].
    fn writable(&mut self) -> &mut NameMaps {
        if self.registering_base {
            &mut self.base
        } else {
            &mut self.local
        }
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

    /// Insert `name → id` into the active view's `functions_by_name`,
    /// asserting the table is still unfrozen.
    pub(crate) fn insert_function(&mut self, name: String, id: FunctionId) {
        self.assert_unfrozen(&format!("insert_function({:?})", name));
        self.writable().functions_by_name.insert(name, id);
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
        let taken = self.local.functions_by_name.contains_key(&name)
            || self.base.functions_by_name.contains_key(&name);
        self.writable().functions_by_name.insert(name, id);
        taken
    }

    /// Insert `name → id` into the active view's `types_by_name`,
    /// asserting the table is still unfrozen.
    pub(crate) fn insert_type(&mut self, name: String, id: TypeId) {
        self.assert_unfrozen(&format!("insert_type({:?})", name));
        let m = self.writable();
        m.types_by_name.insert(name, id);
        m.type_ids.insert(id.0);
    }

    /// Insert `name → id` and return `true` when the name was
    /// already taken. Symmetric with [`Self::try_insert_function`].
    pub(crate) fn try_insert_type(&mut self, name: String, id: TypeId) -> bool {
        self.assert_unfrozen(&format!("try_insert_type({:?})", name));
        let taken = self.local.types_by_name.contains_key(&name)
            || self.base.types_by_name.contains_key(&name);
        let m = self.writable();
        m.type_ids.insert(id.0);
        m.types_by_name.insert(name, id);
        taken
    }

    /// Insert `alias → original` into the active view's `imports_by_name`,
    /// asserting the table is still unfrozen.
    pub(crate) fn insert_import(&mut self, alias: String, original: String) {
        self.assert_unfrozen(&format!("insert_import({:?})", alias));
        self.writable().imports_by_name.insert(alias, original);
    }

    /// Register a module-form `use` alias (`use std::numeric::math;` →
    /// `("math", "std/numeric/math")`). Asserts the table is unfrozen.
    pub(crate) fn insert_module_alias(&mut self, alias: String, prefix: String) {
        self.assert_unfrozen(&format!("insert_module_alias({:?})", alias));
        self.writable().module_aliases.insert(alias, prefix);
    }

    /// Resolve a name through the two views — `local` (this crate) shadows
    /// `base` (stdlib) — the shared shape of every `lookup_*`. The boolean
    /// sibling (`local || base`) drives the collision checks
    /// (`is_name_taken`, `try_insert_*`).
    fn probe<'a, V>(&'a self, sel: impl Fn(&'a NameMaps) -> Option<&'a V>) -> Option<&'a V> {
        sel(&self.local).or_else(|| sel(&self.base))
    }

    /// Look up a module-form `use` alias (`local` then `base`). Returns
    /// the stdlib path prefix (e.g. `"std/numeric/math"`).
    pub(crate) fn lookup_module_alias(&self, alias: &str) -> Option<&str> {
        self.probe(|m| m.module_aliases.get(alias))
            .map(String::as_str)
    }

    /// Insert `name → (id, ty)` into the active view's `globals_by_name`,
    /// asserting the table is still unfrozen.
    pub(crate) fn insert_global(&mut self, name: String, id: GlobalId, ty: HirType) {
        self.assert_unfrozen(&format!("insert_global({:?})", name));
        self.writable().globals_by_name.insert(name, (id, ty));
    }

    /// Look up a top-level function by name (`local` then `base`).
    pub(crate) fn lookup_function(&self, name: &str) -> Option<FunctionId> {
        self.probe(|m| m.functions_by_name.get(name)).copied()
    }

    /// Look up a top-level type (struct / class / trait / enum /
    /// alias) by name (`local` then `base`).
    pub(crate) fn lookup_type(&self, name: &str) -> Option<TypeId> {
        self.probe(|m| m.types_by_name.get(name)).copied()
    }

    /// Look up a `use`-bound name and return the original symbol it
    /// aliases (`local` then `base`).
    pub(crate) fn lookup_import(&self, alias: &str) -> Option<&str> {
        self.probe(|m| m.imports_by_name.get(alias))
            .map(String::as_str)
    }

    /// Look up a top-level global declaration (`local` then `base`).
    /// Returns its id and declared type without cloning.
    pub(crate) fn lookup_global(&self, name: &str) -> Option<(GlobalId, &HirType)> {
        self.probe(|m| m.globals_by_name.get(name))
            .map(|(id, ty)| (*id, ty))
    }

    /// `true` if `id` is the type-id of any registered named type, in
    /// either view. Used by the field-visibility check to decide whether
    /// the owning class was declared in the same compilation unit.
    pub(crate) fn contains_type_id(&self, id: TypeId) -> bool {
        self.local.type_ids.contains(&id.0) || self.base.type_ids.contains(&id.0)
    }

    /// `true` if `id` is a type registered in the **local** view only — a
    /// class declared in this unit, not a stdlib/prelude symbol from `base`.
    /// Used by the field-visibility check so `private`/`protected` access is
    /// granted only to the owning unit (single-crate `base` is empty, so it
    /// matches `contains_type_id` there).
    pub(crate) fn contains_local_type_id(&self, id: TypeId) -> bool {
        self.local.type_ids.contains(&id.0)
    }

    /// Look up `name` across **every** top-level identifier map (both
    /// views) and return the kind of pre-existing binding, if any.
    ///
    /// The maps share a single namespace at the source level (`fn foo`
    /// and `let foo = …` and `use std::io::foo` can't all coexist).
    /// Funnel every collision check through this helper so the rule lives
    /// in one call site. Both `local` (this crate) and `base` (stdlib)
    /// count, so a user item can't shadow a stdlib name.
    pub(crate) fn is_name_taken(&self, name: &str) -> Option<ConflictKind> {
        let has = |sel: &dyn Fn(&NameMaps) -> bool| sel(&self.local) || sel(&self.base);
        if has(&|m| m.functions_by_name.contains_key(name)) {
            Some(ConflictKind::Function)
        } else if has(&|m| m.types_by_name.contains_key(name)) {
            Some(ConflictKind::Type)
        } else if has(&|m| m.globals_by_name.contains_key(name)) {
            Some(ConflictKind::Global)
        } else if has(&|m| {
            m.imports_by_name.contains_key(name) || m.module_aliases.contains_key(name)
        }) {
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
    /// `Console::println(string)` and `Console::println(i32)`).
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
    /// Pair every `ClassMember::Method` of `decl`, in source order, with
    /// the `FunctionId` `preregister_ids` reserved for it (the i-th method
    /// member ↦ `class_method_decl_fids[id][i]`). Both the metadata and
    /// body class walks consume this single iterator, so the positional
    /// `(method, fid)` matching lives in one place; a `None` fid (more
    /// method members than reserved slots) is a pre-pass bug the caller
    /// turns into `pre_pass_missing`. Non-method members are filtered out.
    pub(crate) fn class_methods_with_fids<'d>(
        &self,
        id: TypeId,
        decl: &'d axle_ast::declaration::ClassDecl,
    ) -> impl Iterator<Item = (&'d axle_ast::declaration::FunctionDecl, Option<FunctionId>)> {
        // Snapshot the reserved fids into an owned `Vec` so the returned
        // iterator borrows only `decl` (the method references), not `self`
        // — letting the caller hold `&mut ctx` while consuming it.
        let fids: Vec<FunctionId> = self
            .class_method_decl_fids
            .get(&id)
            .cloned()
            .unwrap_or_default();
        decl.members
            .iter()
            .filter_map(|m| match m {
                axle_ast::declaration::ClassMember::Method(fd) => Some(fd),
                _ => None,
            })
            .enumerate()
            .map(move |(i, fd)| (fd, fids.get(i).copied()))
    }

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
        assert!(nc.ids.local.types_by_name.is_empty());
        assert!(nc.ids.local.functions_by_name.is_empty());
        assert!(nc.ids.local.imports_by_name.is_empty());
        assert!(nc.ids.local.module_aliases.is_empty());
        assert!(nc.ids.local.globals_by_name.is_empty());
        assert!(nc.ids.base.functions_by_name.is_empty());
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
