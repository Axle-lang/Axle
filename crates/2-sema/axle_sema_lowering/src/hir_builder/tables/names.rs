//! Phase-1 name → id tables — *which* item a top-level name denotes.
//!
//! [`IdTable`] answers one question: does this name exist, and what id does it
//! resolve to? It holds every top-level type, function, import, module-form
//! `use` alias and global. Filled by `pre_passes::preregister_ids`, grown during
//! phase-1 body lowering by nested-function lowering, then frozen at the end
//! of the pre-passes — every post-freeze insertion trips an `assert!` so drift
//! fails loudly instead of corrupting resolution.
//!
//! The other question — *what is the shape of the item a name resolved to* —
//! belongs to the sibling `signatures` module.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, GlobalId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use crate::error::{KnownNames, SemanticError};

/// Which of the table's two name views a registration lands in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NameView {
    /// The shared stdlib / prelude view, never cleared between crates.
    Base,
    /// The current crate's own view.
    #[default]
    Local,
}

/// The five top-level name → id maps, grouped so the table can hold a shared
/// `base` (stdlib / prelude) and a per-crate `local` view without duplicating
/// six fields twice. A bare `lookup_*` probes `local` then `base`, so
/// intra-crate resolution stays O(1) and the single live `local` *is* the
/// current crate's namespace.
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
}

/// Phase-1 output: maps every top-level *name* to its identifier.
///
/// Holds two views: `base` (stdlib / prelude symbols, shared across every
/// crate of a workspace build and never cleared) and `local` (the crate
/// currently being lowered — cleared between crates by
/// [`Self::clear_crate_view`] so two crates' identically-named items never
/// collide). A single-crate build leaves `base` empty and keeps everything in
/// `local`, so its behaviour is byte-for-byte the flat table. Every `lookup_*`
/// probes `local` then `base`; collision checks consult both. Fields are
/// module-private to force callers through the typed setters / lookups
/// (`insert_*` / `lookup_*`).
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
    /// Which view `insert_*` target: [`Self::base`] during stdlib synthesis,
    /// [`Self::local`] for user pre-registration. The default is `Local`, so
    /// the single-crate path keeps everything in `local`.
    registering: NameView,
    /// Dedup index for synthesised cross-module stdlib bindings, keyed by
    /// the binding's identity (`stdlib_class::free_function::binding_key`).
    /// Kept separate from `functions_by_name` so the key never enters the
    /// user-callable namespace. Shared across crates (stdlib is one set of
    /// externs).
    synth_bindings: HashMap<String, FunctionId>,
    /// Flipped by [`Self::freeze`] once the pre-passes have populated the
    /// maps. The lower pass must not insert new name → id mappings; the
    /// `insert_*` helpers `assert!` this flag stays `false`.
    frozen: bool,
    /// The top-level type names pass 1 **refused** because the library holds
    /// them — no id was reserved, so nothing is bound to them.
    ///
    /// The decision is taken once, by [`Self::refuse_type_name`], and read by
    /// the lowering pass ([`Self::type_name_refused`]): it walks the AST a
    /// second time and the name still resolves — to the library's class — so a
    /// pass that re-derived the verdict could take an id the refusal never
    /// created. Crate-local by construction, and cleared with the rest of the
    /// crate view: a refusal is a declaration of the crate being lowered, even
    /// when the name it lost lives in `base`.
    refused_type_names: HashSet<String>,
    /// Type names a struct's declaration binds for the default it is
    /// lowering at a literal's site, consulted **before** the crate's own
    /// names: the default was written where those names meant these types,
    /// whatever the site's crate calls (or does not call) them.
    declaring_scope: Vec<(String, TypeId)>,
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
    pub(crate) fn route_inserts_to(&mut self, view: NameView) {
        self.registering = view;
    }

    /// Discard the current crate's `local` view so the next crate's
    /// pre-pass starts from an empty namespace (its bare names can't
    /// collide with this crate's). The shared `base` view is untouched.
    pub(crate) fn clear_crate_view(&mut self) {
        self.local = NameMaps::default();
        self.refused_type_names.clear();
    }

    /// Record that pass 1 refused a declaration its name — the library holds
    /// it, so no id exists for it. The one writer of the verdict.
    pub(crate) fn refuse_type_name(&mut self, name: &str) {
        self.assert_unfrozen(&format!("refuse_type_name({:?})", name));
        self.refused_type_names.insert(name.to_string());
    }

    /// Was this name refused by pass 1? The one reader — asked by the pass
    /// that lowers the declaration, so it leaves alone what was never
    /// reserved.
    pub(crate) fn type_name_refused(&self, name: &str) -> bool {
        self.refused_type_names.contains(name)
    }

    /// The id a declaration written under `name` owns — `None` when pass 1
    /// refused the declaration, so a pre-pass leaves it alone instead of
    /// installing the declaration's tables on the library class the name still
    /// resolves to.
    ///
    /// The door for every pass that walks the declarations of the crate being
    /// lowered. A reference to a type by name keeps [`Self::lookup_type`].
    pub(crate) fn declared_type(&self, name: &str) -> Option<TypeId> {
        if self.type_name_refused(name) {
            return None;
        }
        self.lookup_type(name)
    }

    /// The map `insert_*` writes to, per [`Self::registering`].
    fn writable(&mut self) -> &mut NameMaps {
        match self.registering {
            NameView::Base => &mut self.base,
            NameView::Local => &mut self.local,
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

    /// Record `binding → id` for a synthesised cross-module binding, so the
    /// same binding reached through another import name reuses this
    /// `FunctionId`.
    pub(crate) fn insert_synth_binding(&mut self, binding: String, id: FunctionId) {
        self.assert_unfrozen(&format!("insert_synth_binding({:?})", binding));
        self.synth_bindings.insert(binding, id);
    }

    /// Look up a previously-synthesised binding by its identity.
    pub(crate) fn lookup_synth_binding(&self, binding: &str) -> Option<FunctionId> {
        self.synth_bindings.get(binding).copied()
    }

    /// Insert `name → id` and return `true` when the name was
    /// already taken (so the caller can emit `E0003` without
    /// peeking at the underlying HashMap). Like
    /// [`Self::insert_function`], asserts the table is unfrozen.
    ///
    /// A taken name is left bound to its first declaration: the table
    /// never writes on a collision, so a caller that drops the verdict
    /// cannot bias resolution towards the last declaration of a name it
    /// failed to report. The first declaration is the one E0003 points
    /// the duplicate at, and the one the table keeps.
    pub(crate) fn try_insert_function(&mut self, name: String, id: FunctionId) -> bool {
        self.assert_unfrozen(&format!("try_insert_function({:?})", name));
        let taken = self.local.functions_by_name.contains_key(&name)
            || self.base.functions_by_name.contains_key(&name);
        if !taken {
            self.writable().functions_by_name.insert(name, id);
        }
        taken
    }

    /// Insert `name → id` into the active view's `types_by_name`,
    /// asserting the table is still unfrozen.
    pub(crate) fn insert_type(&mut self, name: String, id: TypeId) {
        self.assert_unfrozen(&format!("insert_type({:?})", name));
        let m = self.writable();
        m.types_by_name.insert(name, id);
    }

    /// The one door for a **generic instantiation's pretty name**
    /// (`HashMap<i64, i64>`): bind it in the active view so a nested occurrence
    /// of that application resolves by name. Idempotent, and a name either view
    /// already holds is kept. Called for a minted instance and for a reused one
    /// alike, because the instance cache spans the program while the view is
    /// cleared between crates.
    pub(crate) fn bind_instance_name(&mut self, name: String, id: TypeId) {
        self.assert_unfrozen(&format!("bind_instance_name({:?})", name));
        if self.lookup_type(&name).is_none() {
            self.writable().types_by_name.insert(name, id);
        }
    }

    /// Insert `name → id` and return `true` when the name was
    /// already taken. Symmetric with [`Self::try_insert_function`],
    /// first declaration kept included.
    pub(crate) fn try_insert_type(&mut self, name: String, id: TypeId) -> bool {
        self.assert_unfrozen(&format!("try_insert_type({:?})", name));
        let taken = self.local.types_by_name.contains_key(&name)
            || self.base.types_by_name.contains_key(&name);
        if !taken {
            self.writable().types_by_name.insert(name, id);
        }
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

    /// The keys `sel` reads in either view.
    fn names_in<'a, V: 'a>(
        &'a self,
        sel: impl Fn(&'a NameMaps) -> &'a HashMap<String, V>,
    ) -> impl Iterator<Item = &'a str> {
        let keys = sel(&self.local).keys().chain(sel(&self.base).keys());
        keys.map(String::as_str)
    }

    /// E0014 for `name`, with the type it was most likely meant to be.
    pub(crate) fn undefined_type(&self, name: &str, span: Span) -> SemanticError {
        let known: KnownNames = self
            .names_in(|m| &m.types_by_name)
            .chain(naming::BUILTIN_TYPE_NAMES)
            .collect();
        SemanticError::undefined_type(name, span).suggesting(name, &known)
    }

    /// E0017 for `name::…`, with the type or the module it was most likely meant
    /// to be.
    pub(crate) fn undefined_namespace(&self, name: &str, span: Span) -> SemanticError {
        let known: KnownNames = self
            .names_in(|m| &m.types_by_name)
            .chain(self.names_in(|m| &m.module_aliases))
            .collect();
        SemanticError::undefined_namespace(name, span).suggesting(name, &known)
    }

    /// E0002 for a call to `name`, with the function it was most likely meant to
    /// be.
    pub(crate) fn undefined_function(&self, name: &str, span: Span) -> SemanticError {
        let known: KnownNames = self
            .names_in(|m| &m.functions_by_name)
            .chain(self.names_in(|m| &m.imports_by_name))
            .collect();
        SemanticError::undefined_function(name, span).suggesting(name, &known)
    }

    /// The top-level names a value position may read.
    pub(crate) fn value_names(&self) -> impl Iterator<Item = &str> {
        self.names_in(|m| &m.globals_by_name)
            .chain(self.names_in(|m| &m.functions_by_name))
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
    /// alias) by name: the declaring scope of a default being lowered, then
    /// `local`, then `base`.
    pub(crate) fn lookup_type(&self, name: &str) -> Option<TypeId> {
        let declared = self
            .declaring_scope
            .iter()
            .find_map(|(bound, id)| (bound == name).then_some(*id));
        declared.or_else(|| self.probe(|m| m.types_by_name.get(name)).copied())
    }

    /// Make `scope` the declaring scope and return the one it replaces, to be
    /// put back by the caller when the default is lowered. A swap rather than
    /// a push: the scope of a default never nests inside another's, and a
    /// caller that forgets to restore leaves a scope no site chose.
    pub(crate) fn swap_declaring_scope(
        &mut self,
        scope: Vec<(String, TypeId)>,
    ) -> Vec<(String, TypeId)> {
        mem::replace(&mut self.declaring_scope, scope)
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
/// `E0004` (use-alias clash) — both surface as a single
/// `SemanticError::duplicate_declaration`, but the categorisation
/// gives a diagnostic split a typed handle.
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
    use crate::hir_builder::tables::{NamingCache, SignatureTable};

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
    /// A name held by the shared base stays bound there; one absent from both
    /// views lands in the current crate view and vanishes with it.
    #[test]
    fn test_bind_instance_name_binds_only_an_absent_name() {
        let mut t = IdTable::default();
        t.bind_instance_name("Model<i32>".into(), TypeId::new(4));
        assert_eq!(t.lookup_type("Model<i32>"), Some(TypeId::new(4)));
        t.bind_instance_name("Model<i32>".into(), TypeId::new(9));
        assert_eq!(t.lookup_type("Model<i32>"), Some(TypeId::new(4)));
        t.clear_crate_view();
        assert_eq!(t.lookup_type("Model<i32>"), None);
        t.bind_instance_name("Model<i32>".into(), TypeId::new(4));
        assert_eq!(t.lookup_type("Model<i32>"), Some(TypeId::new(4)));
    }

    #[test]
    #[should_panic(expected = "IdTable mutated after freeze")]
    fn bind_instance_name_after_freeze_panics() {
        let mut t = IdTable::default();
        t.freeze();
        t.bind_instance_name("Late<i32>".into(), TypeId::new(0));
    }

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

    /// A collision reports `true` and writes nothing: the first binding
    /// stays, so a caller that ignored the verdict could not have moved
    /// resolution onto the last declaration.
    #[test]
    fn test_try_insert_function_collision_keeps_the_first_binding() {
        let mut t = IdTable::default();
        assert!(!t.try_insert_function("dup".into(), FunctionId::new(1)));
        assert!(t.try_insert_function("dup".into(), FunctionId::new(2)));
        assert_eq!(t.lookup_function("dup"), Some(FunctionId::new(1)));
    }

    #[test]
    fn test_try_insert_type_collision_keeps_the_first_binding() {
        let mut t = IdTable::default();
        assert!(!t.try_insert_type("Dup".into(), TypeId::new(1)));
        assert!(t.try_insert_type("Dup".into(), TypeId::new(2)));
        assert_eq!(t.lookup_type("Dup"), Some(TypeId::new(1)));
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
