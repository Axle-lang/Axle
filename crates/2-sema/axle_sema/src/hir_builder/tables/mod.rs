//! Naming and signature tables shared across the AST → HIR pipeline.
//!
//! Each pass can express its phase in its type signature: a pass
//! that only reads names takes `&IdTable`, a pass that consumes
//! layout info takes `&SignatureTable`, and the lowering pass that
//! mutates both uses `&mut NamingCache`.
//!
//! - [`IdTable`] — phase 1 output: top-level name → id maps. Filled
//!   by `passes::preregister_ids`, grown by nested-function lowering,
//!   then frozen at the end of phase 1 (read-only after `freeze()`).
//! - [`SignatureTable`] — phase 2 output: shape (field layout,
//!   method tables, class-vs-struct marker) keyed by `TypeId`.
//!   Filled by `passes::preregister_signatures` /
//!   `passes::lower_declarations`.
//! - [`NamingCache`] — façade combining both, threaded through
//!   `LowerCtx`. New code should consume the typed sub-tables
//!   directly.

mod signatures;
use crate::hir_builder::module_key::ModuleKey;
use axle_hir::{FunctionId, GlobalId, HirType, MethodId, TypeId};
pub(crate) use signatures::resolve_user_type_in;
pub(crate) use signatures::{NamingCache, SignatureTable};
use std::collections::{HashMap, HashSet};

/// One record in a type's field layout.
#[derive(Debug, Clone)]
pub(crate) struct FieldLayoutEntry {
    pub name: String,
    pub ty: HirType,
    /// Captured from the AST `StructField.visibility` at registration
    /// time so the field-access and field-write paths can enforce it.
    pub visibility: axle_ast::Visibility,
    /// The module that **declared** this field — not the module of the
    /// class the layout is keyed on. A flattened layout carries a base's
    /// fields, and a private field belongs to whoever wrote it rather
    /// than to whichever subclass inherited it across a file boundary.
    pub declared_in: ModuleKey,
    /// `readonly` field — `lvalue::convert` rejects writes outside the
    /// owning class's constructor.
    pub is_readonly: bool,
    /// The declaration's `= expr`, kept as source so a struct literal that
    /// omits this field can lower it **at the literal's site**.
    ///
    /// It is source, not a lowered `HirExpr`, because that is what it means: a
    /// default stands in for what the author would otherwise have written in
    /// the literal, so it is evaluated where the literal is — once per
    /// construction, in that scope, with that scope's diagnostics. Lowering it
    /// once at the declaration would share one node across every site, and a
    /// shared `HirNodeId` collides in any pass that memoises on one.
    pub default: Option<axle_ast::Expression>,
}

/// One record in a class's method table.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MethodEntry {
    pub method: MethodId,
    pub function: FunctionId,
}

/// Phase-1 output: maps every top-level *name* to its identifier.
///
/// Filled by `passes::preregister_ids` for every top-level item, then
/// grown during phase-1 body lowering by nested-function lowering
/// (`stmt::lower_nested_function` inserts each nested `fn`'s
/// `name → FunctionId`). Frozen by [`IdTable::freeze`] at the end of
/// phase 1, after which it is genuinely read-only. The maps answer:
/// "does this name exist, and what id does it resolve to?".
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
    /// Mirror of `types_by_name`'s value set for O(1) `contains_local_type_id`.
    type_ids: HashSet<TypeId>,
}

/// Whether a generic instantiation counts as declared in the unit being
/// compiled — the input to the field-access rule.
///
/// A named type rather than a `bool`, because `insert(name, id, true)` at the
/// call site says nothing about which way `true` runs (CONV-015).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstanceLocality {
    /// The template is a user declaration in this unit: its instantiation's
    /// private fields are reachable, as the template's are.
    DeclaredHere,
    /// The template came from the stdlib (synthesised on `use`): its private
    /// fields stay private, whatever the instantiation.
    FromStdlib,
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
        m.type_ids.insert(id);
    }

    /// Insert `name → id` for a **generic instantiation's pretty name**
    /// (`HashMap<i64, i64>`), so a nested occurrence of that application
    /// resolves by name.
    ///
    /// `type_ids` means "declared in *this* unit" and is what grants `private` /
    /// unpublished field access ([`Self::contains_local_type_id`]). Both
    /// extremes are wrong for an instantiation: registering every one makes
    /// `m.mask = …` on a stdlib `HashMap` legal (caught by
    /// `compile_fail/classes/private_field_stdlib_container_write.axle`), and
    /// registering none makes a user's own `struct Pair<A, B>` refuse `p.k`.
    ///
    /// The caller decides, because the distinction is not visible here: a stdlib
    /// class is *synthesised into* the using unit on `use`, so its template sits
    /// in `type_ids` exactly like a user declaration. What separates them is
    /// `HirProgram::stdlib_classes`.
    pub(crate) fn insert_instance_type_name(
        &mut self,
        name: String,
        id: TypeId,
        locality: InstanceLocality,
    ) {
        self.assert_unfrozen(&format!("insert_instance_type_name({:?})", name));
        let m = self.writable();
        m.types_by_name.insert(name, id);
        if matches!(locality, InstanceLocality::DeclaredHere) {
            m.type_ids.insert(id);
        }
    }

    /// Insert `name → id` and return `true` when the name was
    /// already taken. Symmetric with [`Self::try_insert_function`].
    pub(crate) fn try_insert_type(&mut self, name: String, id: TypeId) -> bool {
        self.assert_unfrozen(&format!("try_insert_type({:?})", name));
        let taken = self.local.types_by_name.contains_key(&name)
            || self.base.types_by_name.contains_key(&name);
        let m = self.writable();
        m.type_ids.insert(id);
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

    /// `true` if `id` is a type registered in the **local** view only — a
    /// class declared in this unit, not a stdlib/prelude symbol from `base`.
    /// Used by the field-visibility check so an unpublished access is
    /// granted only to the owning unit (single-crate `base` is empty, so
    /// `local` is the whole set there).
    pub(crate) fn contains_local_type_id(&self, id: TypeId) -> bool {
        self.local.type_ids.contains(&id)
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
